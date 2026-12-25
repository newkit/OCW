//! The road vehicles' picture sheets (spec 14 Phase 18, 18E *Materials*;
//! realism plan TX30): what is drawn on a vehicle's surfaces beyond its
//! shape – door gaps, handles, window frames and seals, grilles, wheels,
//! lamp lenses, tarpaulins, number plates, the seats behind the glass – as
//! one array texture with a layer per model ([`trailer`](TRAILER) and
//! [`COMMON`] with them). All of it is our own drawing, made here at the
//! first vehicle: nothing to download, no make, no logo, no real plate.
//!
//! Two channels: **R** how bright the surface is ([`NEUTRAL`] leaves its
//! colour as it is, less is a gap or shade, more a lit edge), **G** what
//! else it is there, by the vertex's role (`vehicle.wesl`): on paint black
//! plastic (on a bus the operator's second colour), on glass the painted
//! frame round it, on a plate the blue band, on a cargo box the haulier's
//! stripe, on a wheel a hole.
//!
//! A model's layer has its views as cells ([`View`]), each in the model's
//! own metres ([`Sheet::uv`]): the picture is laid on it along the axis the
//! surface faces. A door's line is where the door of that model is
//! ([`BodyLines`]); a car's windows, pillars and lamps are parts of its file.

use ocw_assets::model::Model;
use ocw_assets::vehicles::{BodyLines, Vehicle};

use super::look::VehicleModel;

/// The layers of the array: one per model ([`VehicleModel::ALL`]'s order),
/// the articulated lorry's trailer, and what all share. **Never a multiple
/// of six:** WebGL 2 takes a square array of 6, 12, … layers for cube maps.
pub const LAYERS: usize = 11;
pub const TRAILER: usize = 9;
pub const COMMON: usize = 10;

/// R where the surface keeps its colour (`vehicle.wesl` multiplies by 1.25).
pub const NEUTRAL: f32 = 0.8;

/// The margin inside a cell, which its picture goes on into (share of the
/// sheet: 4 of 1024 texels).
const MARGIN: f32 = 4.0 / 1024.0;

/// A cell of a layer: u0, v0, width, height (v down).
type Cell = [f32; 4];

/// The views of a model's layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// Both sides: across z (the front at the left), up y.
    Side,
    /// Across x, up y.
    Front,
    Rear,
    /// Across z, up x.
    Top,
}

impl View {
    pub const ALL: [View; 4] = [View::Side, View::Front, View::Rear, View::Top];

    pub const fn cell(self) -> Cell {
        match self {
            View::Side => [0.0, 0.0, 1.0, 0.40],
            View::Front => [0.0, 0.40, 0.36, 0.36],
            View::Rear => [0.36, 0.40, 0.36, 0.36],
            View::Top => [0.0, 0.76, 1.0, 0.24],
        }
    }

    /// The view a face with the normal `n` takes. Glass is seen from the
    /// front or the side also where it lies flat.
    pub fn of(n: [f32; 3], glass: bool) -> View {
        let [x, y, z] = n;
        if x.abs() >= z.abs() && x.abs() > 0.5 {
            View::Side
        } else if y.abs() > 0.7 && !(glass && z.abs() > 0.25) {
            View::Top
        } else if z < 0.0 {
            View::Front
        } else {
            View::Rear
        }
    }
}

/// The inside behind the side windows and behind the windscreen: the side's
/// and the front's (and the rear's) metres again, smaller (`vehicle.wesl`).
pub const INSIDE_SIDE: Cell = [0.72, 0.40, 0.28, 0.18];
pub const INSIDE_FRONT: Cell = [0.72, 0.58, 0.28, 0.18];

/// The cells of the common layer.
pub mod common {
    use super::Cell;
    /// Wheels, the tyre's outer edge on the cell's: a car's cast rim, a
    /// lorry's or bus's steel one, a tractor's, a motorbike's.
    pub const WHEELS: [Cell; 4] = [
        [0.0, 0.0, 0.25, 0.25],
        [0.25, 0.0, 0.25, 0.25],
        [0.50, 0.0, 0.25, 0.25],
        [0.75, 0.0, 0.25, 0.25],
    ];
    /// One side of a polygonal tyre's road tread.
    pub const TREAD: Cell = [0.0, 0.25, 0.25, 0.125];
    pub const LENS_HEAD: Cell = [0.50, 0.25, 0.125, 0.125];
    pub const LENS_REAR: Cell = [0.625, 0.25, 0.125, 0.125];
    pub const LENS_INDICATOR: Cell = [0.75, 0.25, 0.125, 0.125];
    /// Nothing drawn: the vertex colour as it is.
    pub const BLANK: Cell = [0.875, 0.25, 0.125, 0.125];
    /// The first number plate; [`super::PLATE_TEXTS`] beside each other, the
    /// [`super::PlateStyle`]s below each other.
    pub const PLATE: Cell = [0.0, 0.375, 0.25, 0.0625];
    /// The same for a motorbike's (two lines).
    pub const PLATE_TWO: Cell = [0.0, 0.5625, 0.1875, 0.125];
    /// A bus's destination.
    pub const SIGN: Cell = [0.0, 0.9375, 0.5, 0.0625];
    /// Noise that repeats (R in patches, for dirt and wear; G per texel,
    /// for flakes and drops), with [`NOISE_EDGE`] of itself around it.
    pub const NOISE: Cell = [0.75, 0.5625, 0.25, 0.25];
    pub const NOISE_EDGE: f32 = 1.0 / 64.0;
}

/// The plates of a region (their shape's colours; no arms, no country).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlateStyle {
    /// White with a blue band at the left: Germany, Spain, Austria.
    Band = 0,
    /// White on black: Liechtenstein.
    Black = 1,
    /// White without a band: Switzerland.
    Plain = 2,
}

impl PlateStyle {
    pub const ALL: [Self; 3] = [Self::Band, Self::Black, Self::Plain];

    /// Of a place (latitude, longitude °).
    pub fn of(lat: f64, lon: f64) -> Self {
        if (47.04..47.28).contains(&lat) && (9.47..9.64).contains(&lon) {
            Self::Black
        } else if (45.8..47.6).contains(&lat) && (5.9..9.47).contains(&lon) {
            Self::Plain
        } else {
            Self::Band
        }
    }
}

/// What the number plates say. **None can be a real one** ([`could_be_real`]):
/// "OCW" is no district of Germany, Austria, Switzerland or Liechtenstein, a
/// Spanish plate begins with its digits and Andorra's has one letter; and
/// none of these countries lets the digits after the letters begin with 0.
pub const PLATE_TEXTS: [&str; 4] = ["OCW 0417", "OCW 0862", "OCW 0235", "OCW 0790"];

/// Whether `text` looks like a plate somebody could have in the countries we
/// ride in. Only what we draw needs to be told apart: letters, then digits.
pub fn could_be_real(text: &str) -> bool {
    let t: String = text.chars().filter(|c| c.is_alphanumeric()).collect();
    let letters = t.chars().take_while(|c| c.is_alphabetic()).count();
    let digits = &t[letters..];
    !(t.starts_with("OCW") && letters == 3 && digits.starts_with('0'))
}

/// The bus's destination sign.
const SIGN_TEXT: &str = "07 OCW";

/// A picture in the making: a square layer of (R, G) in 0 … 1.
struct Layer {
    px: usize,
    data: Vec<[f32; 2]>,
}

/// Metres (or whatever a cell is measured in) on a cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Map {
    cell: Cell,
    lo: [f32; 2],
    size: [f32; 2],
}

impl Map {
    fn new(cell: Cell, lo: [f32; 2], hi: [f32; 2]) -> Self {
        Self {
            cell,
            lo,
            size: [(hi[0] - lo[0]).max(1e-3), (hi[1] - lo[1]).max(1e-3)],
        }
    }

    /// The cell from 0 to 1 each way.
    fn unit(cell: Cell) -> Self {
        Self::new(cell, [0.0; 2], [1.0; 2])
    }

    /// Texture units a metre, across and up (up is −v).
    pub fn scale(&self) -> [f32; 2] {
        [
            (self.cell[2] - 2.0 * MARGIN) / self.size[0],
            -(self.cell[3] - 2.0 * MARGIN) / self.size[1],
        ]
    }

    pub fn uv(&self, a: f32, b: f32) -> [f32; 2] {
        let s = self.scale();
        [
            self.cell[0] + MARGIN + (a - self.lo[0]) * s[0],
            self.cell[1] + self.cell[3] - MARGIN + (b - self.lo[1]) * s[1],
        ]
    }

    fn metres(&self, u: f32, v: f32) -> [f32; 2] {
        let s = self.scale();
        [
            self.lo[0] + (u - self.cell[0] - MARGIN) / s[0],
            self.lo[1] + (v - self.cell[1] - self.cell[3] + MARGIN) / s[1],
        ]
    }
}

/// Draws on one cell in its metres.
struct Pen<'a> {
    layer: &'a mut Layer,
    map: Map,
}

/// What a shape sets (`None`: leaves it).
#[derive(Clone, Copy)]
struct Ink(Option<f32>, Option<f32>);

/// A gap between panels, black rubber, a lit edge.
const GAP: Ink = Ink(Some(0.16), None);
const SOFT_GAP: Ink = Ink(Some(0.45), None);
const EDGE: Ink = Ink(Some(0.95), None);
/// The surface's other material, undimmed.
const OTHER: Ink = Ink(Some(NEUTRAL), Some(1.0));
const OWN: Ink = Ink(Some(NEUTRAL), Some(0.0));

type Box2 = [f32; 4];

impl Pen<'_> {
    /// Calls `f(value, a, b)` for every texel of the cell within `bounds`.
    fn each(&mut self, bounds: Box2, mut f: impl FnMut(&mut [f32; 2], f32, f32)) {
        let px = self.layer.px as f32;
        let [u0, v0, w, h] = self.map.cell;
        let (p, q) = (
            self.map.uv(bounds[0], bounds[3]),
            self.map.uv(bounds[2], bounds[1]),
        );
        let at = |t: f32, lo: f32, hi: f32| ((t.clamp(lo, hi) * px).round()) as usize;
        let xs = at(p[0], u0, u0 + w)..at(q[0] + 1.0 / px, u0, u0 + w);
        let ys = at(p[1], v0, v0 + h)..at(q[1] + 1.0 / px, v0, v0 + h);
        for y in ys {
            for x in xs.clone() {
                let [a, b] = self
                    .map
                    .metres((x as f32 + 0.5) / px, (y as f32 + 0.5) / px);
                f(&mut self.layer.data[y * self.layer.px + x], a, b);
            }
        }
    }

    /// A texel's size (m; the larger way).
    fn texel(&self) -> f32 {
        let s = self.map.scale();
        let px = self.layer.px as f32;
        (1.0 / (s[0].abs() * px)).max(1.0 / (s[1].abs() * px))
    }

    /// Fills where the distance `d` (m) is below 0, its edge a texel soft.
    fn fill(&mut self, bounds: Box2, ink: Ink, d: impl Fn(f32, f32) -> f32) {
        let t = self.texel();
        let b = [bounds[0] - t, bounds[1] - t, bounds[2] + t, bounds[3] + t];
        self.each(b, |v, x, y| {
            let k = (0.5 - d(x, y) / t).clamp(0.0, 1.0);
            for (c, want) in v.iter_mut().zip([ink.0, ink.1]) {
                if let Some(w) = want {
                    *c += (w - *c) * k;
                }
            }
        });
    }

    /// Multiplies R by `f`.
    fn shade(&mut self, bounds: Box2, f: impl Fn(f32, f32) -> f32) {
        self.each(bounds, |v, x, y| v[0] = (v[0] * f(x, y)).clamp(0.0, 1.0));
    }

    fn all(&self) -> Box2 {
        let m = &self.map;
        let e = 0.1 * m.size[0].max(m.size[1]);
        [
            m.lo[0] - e,
            m.lo[1] - e,
            m.lo[0] + m.size[0] + e,
            m.lo[1] + m.size[1] + e,
        ]
    }

    fn rect(&mut self, r: Box2, round: f32, ink: Ink) {
        self.fill(r, ink, |x, y| rect_d(r, round, x, y));
    }

    /// The outline of a rounded rectangle, `w` wide.
    fn frame(&mut self, r: Box2, round: f32, w: f32, ink: Ink) {
        let b = [r[0] - w, r[1] - w, r[2] + w, r[3] + w];
        self.fill(b, ink, |x, y| rect_d(r, round, x, y).abs() - 0.5 * w);
    }

    fn disc(&mut self, c: [f32; 2], r: f32, ink: Ink) {
        self.fill([c[0] - r, c[1] - r, c[0] + r, c[1] + r], ink, |x, y| {
            (x - c[0]).hypot(y - c[1]) - r
        });
    }

    fn ring(&mut self, c: [f32; 2], r: f32, w: f32, ink: Ink) {
        let o = r + w;
        self.fill([c[0] - o, c[1] - o, c[0] + o, c[1] + o], ink, |x, y| {
            ((x - c[0]).hypot(y - c[1]) - r).abs() - 0.5 * w
        });
    }

    /// A polyline `w` wide with round ends.
    fn line(&mut self, pts: &[[f32; 2]], w: f32, ink: Ink) {
        for s in pts.windows(2) {
            let (p, q) = (s[0], s[1]);
            let b = [
                p[0].min(q[0]) - w,
                p[1].min(q[1]) - w,
                p[0].max(q[0]) + w,
                p[1].max(q[1]) + w,
            ];
            self.fill(b, ink, |x, y| seg_d(p, q, x, y) - 0.5 * w);
        }
    }

    /// A convex polygon, its sides moved in by `inset` (m; −: out).
    fn poly(&mut self, pts: &[[f32; 2]], inset: f32, ink: Ink) {
        let b = bounds(pts, inset.abs());
        self.fill(b, ink, |x, y| poly_d(pts, x, y) + inset);
    }

    /// A gap in the panels: dark, with a lit edge under or behind it.
    fn gap(&mut self, pts: &[[f32; 2]]) {
        let w = (1.1 * self.texel()).max(0.006);
        let lit: Vec<[f32; 2]> = pts.iter().map(|p| [p[0] + w, p[1] - w]).collect();
        self.line(&lit, w, EDGE);
        self.line(pts, w, GAP);
    }

    /// A text of [`glyph`]s in `r`, its strokes `w` wide.
    fn text(&mut self, text: &str, r: Box2, w: f32, ink: Ink) {
        // A letter is 0.6 wide and 1 high, with 0.25 between two.
        let n = text.chars().count() as f32;
        let wide = 0.6 * n + 0.25 * (n - 1.0);
        let (sx, sy) = ((r[2] - r[0]) / wide, r[3] - r[1]);
        for (i, c) in text.chars().enumerate() {
            let x0 = r[0] + 0.85 * i as f32 * sx;
            for stroke in glyph(c) {
                let pts: Vec<[f32; 2]> = stroke
                    .iter()
                    .map(|p| [x0 + p[0] * sx, r[1] + p[1] * sy])
                    .collect();
                self.line(&pts, w, ink);
            }
        }
    }
}

fn rect_d(r: Box2, round: f32, x: f32, y: f32) -> f32 {
    let dx = (x - 0.5 * (r[0] + r[2])).abs() - 0.5 * (r[2] - r[0]) + round;
    let dy = (y - 0.5 * (r[1] + r[3])).abs() - 0.5 * (r[3] - r[1]) + round;
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - round
}

fn seg_d(p: [f32; 2], q: [f32; 2], x: f32, y: f32) -> f32 {
    let d = [q[0] - p[0], q[1] - p[1]];
    let l = (d[0] * d[0] + d[1] * d[1]).max(1e-12);
    let t = (((x - p[0]) * d[0] + (y - p[1]) * d[1]) / l).clamp(0.0, 1.0);
    (x - p[0] - t * d[0]).hypot(y - p[1] - t * d[1])
}

/// The distance to a convex polygon's border (inside negative; outside a
/// corner a little short, which only rounds it).
fn poly_d(pts: &[[f32; 2]], x: f32, y: f32) -> f32 {
    let area: f32 = (0..pts.len())
        .map(|i| {
            let (p, q) = (pts[i], pts[(i + 1) % pts.len()]);
            p[0] * q[1] - q[0] * p[1]
        })
        .sum();
    let turn = area.signum();
    (0..pts.len())
        .map(|i| {
            let (p, q) = (pts[i], pts[(i + 1) % pts.len()]);
            let d = [q[0] - p[0], q[1] - p[1]];
            let l = d[0].hypot(d[1]).max(1e-6);
            turn * ((x - p[0]) * d[1] - (y - p[1]) * d[0]) / l
        })
        .fold(f32::MIN, f32::max)
}

fn bounds(pts: &[[f32; 2]], by: f32) -> Box2 {
    let f = |k: usize, g: fn(f32, f32) -> f32, s: f32| pts.iter().map(|p| p[k]).fold(s, g);
    [
        f(0, f32::min, f32::MAX) - by,
        f(1, f32::min, f32::MAX) - by,
        f(0, f32::max, f32::MIN) + by,
        f(1, f32::max, f32::MIN) + by,
    ]
}

/// The strokes of the letters and digits the plates and the bus need, 0.6
/// wide and 1 high.
fn glyph(c: char) -> Vec<Vec<[f32; 2]>> {
    let o = vec![
        [0.15, 0.0],
        [0.0, 0.15],
        [0.0, 0.85],
        [0.15, 1.0],
        [0.45, 1.0],
        [0.6, 0.85],
        [0.6, 0.15],
        [0.45, 0.0],
        [0.15, 0.0],
    ];
    let six = vec![
        [0.5, 1.0],
        [0.2, 0.9],
        [0.0, 0.5],
        [0.0, 0.15],
        [0.15, 0.0],
        [0.45, 0.0],
        [0.6, 0.15],
        [0.6, 0.42],
        [0.45, 0.56],
        [0.1, 0.5],
    ];
    match c {
        '0' | 'O' => vec![o],
        'C' => vec![vec![
            [0.6, 0.8],
            [0.45, 1.0],
            [0.15, 1.0],
            [0.0, 0.85],
            [0.0, 0.15],
            [0.15, 0.0],
            [0.45, 0.0],
            [0.6, 0.2],
        ]],
        'W' => vec![vec![
            [-0.03, 1.0],
            [0.13, 0.0],
            [0.3, 0.75],
            [0.47, 0.0],
            [0.63, 1.0],
        ]],
        '1' => vec![vec![[0.12, 0.8], [0.35, 1.0], [0.35, 0.0]]],
        '2' => vec![vec![
            [0.0, 0.82],
            [0.15, 1.0],
            [0.45, 1.0],
            [0.6, 0.85],
            [0.6, 0.62],
            [0.0, 0.0],
            [0.6, 0.0],
        ]],
        '3' => vec![
            vec![
                [0.0, 0.88],
                [0.15, 1.0],
                [0.45, 1.0],
                [0.6, 0.85],
                [0.6, 0.64],
                [0.45, 0.52],
                [0.25, 0.52],
            ],
            vec![
                [0.45, 0.52],
                [0.6, 0.38],
                [0.6, 0.15],
                [0.45, 0.0],
                [0.15, 0.0],
                [0.0, 0.12],
            ],
        ],
        '4' => vec![vec![[0.45, 0.0], [0.45, 1.0], [0.0, 0.28], [0.6, 0.28]]],
        '5' => vec![vec![
            [0.55, 1.0],
            [0.06, 1.0],
            [0.03, 0.56],
            [0.42, 0.58],
            [0.6, 0.42],
            [0.6, 0.15],
            [0.45, 0.0],
            [0.15, 0.0],
            [0.0, 0.12],
        ]],
        '6' => vec![six],
        '7' => vec![vec![[0.0, 1.0], [0.6, 1.0], [0.22, 0.0]]],
        '8' => vec![
            vec![
                [0.15, 0.52],
                [0.0, 0.66],
                [0.0, 0.85],
                [0.15, 1.0],
                [0.45, 1.0],
                [0.6, 0.85],
                [0.6, 0.66],
                [0.45, 0.52],
                [0.15, 0.52],
            ],
            vec![
                [0.15, 0.52],
                [0.0, 0.38],
                [0.0, 0.15],
                [0.15, 0.0],
                [0.45, 0.0],
                [0.6, 0.15],
                [0.6, 0.38],
                [0.45, 0.52],
            ],
        ],
        '9' => vec![six.iter().map(|p| [0.6 - p[0], 1.0 - p[1]]).collect()],
        _ => Vec::new(),
    }
}

/// The glass of a car's cabin, from its file: at its foot and at its top the
/// front and rear end (z), the half width (x) and the height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Greenhouse {
    pub foot: [f32; 4],
    pub top: [f32; 4],
}

impl Greenhouse {
    fn of(glass: &[[f32; 3]]) -> Option<Self> {
        let (lo, hi) = glass
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p[1]), h.max(p[1])));
        if lo >= hi {
            return None;
        }
        // (Curved panes end at many heights: the lowest and the highest
        // third.)
        let at = |y: f32| {
            let mut e = [f32::MAX, f32::MIN, 0.0, y];
            for p in glass.iter().filter(|p| (p[1] - y).abs() < 0.3 * (hi - lo)) {
                e[0] = e[0].min(p[2]);
                e[1] = e[1].max(p[2]);
                e[2] = e[2].max(p[0].abs());
            }
            e
        };
        Some(Self {
            foot: at(lo),
            top: at(hi),
        })
    }

    /// Its outline from the side, foot front first.
    fn side(&self) -> [[f32; 2]; 4] {
        let (f, t) = (self.foot, self.top);
        [[f[0], f[3]], [f[1], f[3]], [t[1], t[3]], [t[0], t[3]]]
    }
}

/// What a model's layer is drawn from: the file's size, wheels and glass.
#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    pub layer: usize,
    model: VehicleModel,
    lo: [f32; 3],
    hi: [f32; 3],
    /// The wheels' places from the side: z, y, radius.
    wheels: Vec<[f32; 3]>,
    house: Option<Greenhouse>,
    /// Where a car's and the van's doors, lamps and edges are.
    lines: Option<BodyLines>,
}

impl Sheet {
    /// Of `model`'s file, or (`trailer`) of its trailer about the kingpin.
    pub fn new(id: VehicleModel, model: &Model, trailer: bool) -> Self {
        let own = |i: usize| {
            let on = model
                .node("trailer")
                .is_some_and(|t| i == t || model.is_below(i, t));
            on == trailer && !model.under_named(i, |n| n == "lod1" || n.starts_with("col_"))
        };
        let base = model
            .node("trailer")
            .filter(|_| trailer)
            .map_or([0.0; 3], |t| model.world(t).translation.into());
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        let mut wheels = Vec::new();
        let mut glass = Vec::new();
        for (i, n) in model.nodes.iter().enumerate() {
            if !own(i) || n.primitives.is_empty() {
                continue;
            }
            let xf = model.world(i);
            let wheel = n.name.starts_with("wheel_");
            let mut r = 0.0f32;
            for p in &n.primitives {
                for q in &p.positions {
                    let w: [f32; 3] = xf.transform_point3((*q).into()).into();
                    let w = [w[0] - base[0], w[1] - base[1], w[2] - base[2]];
                    for k in 0..3 {
                        lo[k] = lo[k].min(w[k]);
                        hi[k] = hi[k].max(w[k]);
                    }
                    r = r.max(q[1].hypot(q[2]));
                    if !wheel && model.materials[p.material].name == "glass" {
                        glass.push(w);
                    }
                }
            }
            if wheel {
                let t = xf.translation;
                wheels.push([t.z - base[2], t.y - base[1], r]);
            }
        }
        let car = matches!(
            id,
            VehicleModel::Hatchback | VehicleModel::Saloon | VehicleModel::Suv
        );
        Self {
            layer: if trailer {
                TRAILER
            } else {
                VehicleModel::ALL.iter().position(|m| *m == id).unwrap_or(0)
            },
            model: id,
            lo,
            hi,
            wheels,
            house: if car { Greenhouse::of(&glass) } else { None },
            lines: Vehicle::ALL
                .into_iter()
                .find(|v| v.file().strip_suffix(".glb") == Some(id.id()))
                .and_then(Vehicle::lines),
        }
    }

    fn map(&self, view: View) -> Map {
        let (l, h) = (self.lo, self.hi);
        let (a, b) = match view {
            View::Side => ([l[2], l[1]], [h[2], h[1]]),
            View::Front | View::Rear => ([l[0], l[1]], [h[0], h[1]]),
            View::Top => ([l[2], l[0]], [h[2], h[0]]),
        };
        Map::new(view.cell(), a, b)
    }

    /// The view a face at `p` with the normal `n` takes: as [`View::of`],
    /// but the walls of a car's wheel housings take the side's arch, not the
    /// lamps and openings of the nose and the tail far before them.
    pub fn view_at(&self, n: [f32; 3], glass: bool, p: [f32; 3]) -> View {
        let v = View::of(n, glass);
        let end = match v {
            View::Front => p[2] - self.lo[2],
            View::Rear => self.hi[2] - p[2],
            _ => return v,
        };
        let over_a_wheel = self
            .wheels
            .iter()
            .any(|w| (p[2] - w[0]).abs() < w[2] * 1.4 && p[1] < w[1] + w[2] * 1.4);
        if self.lines.is_some() && !glass && end > 0.35 && over_a_wheel {
            View::Side
        } else {
            v
        }
    }

    /// Where the point `p` (model metres) of a face in `view` lies.
    pub fn uv(&self, view: View, p: [f32; 3]) -> [f32; 2] {
        let m = self.map(view);
        match view {
            View::Side => m.uv(p[2], p[1]),
            View::Front | View::Rear => m.uv(p[0], p[1]),
            View::Top => m.uv(p[2], p[0]),
        }
    }

    /// Texture units a metre: the side's (across, up), the front's.
    pub fn scales(&self) -> [f32; 4] {
        let (s, f) = (self.map(View::Side).scale(), self.map(View::Front).scale());
        [s[0], s[1], f[0], f[1]]
    }

    fn draw(&self, layer: &mut Layer) {
        let mut d = Draw { s: self, layer };
        d.inside();
        match (self.layer, self.model) {
            (TRAILER, _) => d.tarpaulin(),
            (_, VehicleModel::Hatchback | VehicleModel::Saloon | VehicleModel::Suv) => d.car(),
            (_, VehicleModel::Van) => d.van(),
            (_, VehicleModel::RigidLorry) => {
                d.cab(-3.8, -1.55, 3.05);
                d.box_body(-1.40, 4.4, 1.10, 3.65);
            }
            (_, VehicleModel::ArticulatedLorry) => d.cab(-3.15, -0.90, 3.25),
            (_, VehicleModel::Bus) => d.bus(),
            (_, VehicleModel::Motorbike) => d.motorbike(),
            (_, VehicleModel::Tractor) => d.tractor(),
        }
        d.arches();
    }
}

struct Draw<'a> {
    s: &'a Sheet,
    layer: &'a mut Layer,
}

impl Draw<'_> {
    fn view(&mut self, v: View) -> Pen<'_> {
        Pen {
            map: self.s.map(v),
            layer: self.layer,
        }
    }

    /// The wheel wells: black over the wheels, with a rolled lip.
    fn arches(&mut self) {
        // (The heavy ones' and the motorbike's are in their shape.)
        if !matches!(
            self.s.model,
            VehicleModel::Hatchback | VehicleModel::Saloon | VehicleModel::Suv | VehicleModel::Van
        ) {
            return;
        }
        let wheels = self.s.wheels.clone();
        let mut p = self.view(View::Side);
        for [z, y, r] in wheels {
            p.disc([z, y], r + 0.075, SOFT_GAP);
            p.ring([z, y], r + 0.06, 0.012, EDGE);
            p.disc([z, y], r + 0.045, Ink(Some(0.12), Some(1.0)));
        }
    }

    /// Behind the windows: the dark cabin, the seats and headrests, and the
    /// light of the windows on the other side (G).
    fn inside(&mut self) {
        let s = self.s;
        let (side, front) = (s.map(View::Side), s.map(View::Front));
        let mut p = Pen {
            map: Map {
                cell: INSIDE_SIDE,
                ..side
            },
            layer: self.layer,
        };
        let all = p.all();
        p.rect(all, 0.0, Ink(Some(0.30), Some(0.0)));
        let y_top = s.hi[1];
        match s.model {
            VehicleModel::Bus => bus_inside(&mut p),
            VehicleModel::RigidLorry | VehicleModel::ArticulatedLorry => {
                // The window opposite, the bunk's curtain, the driver.
                let zf = s.lo[2];
                p.rect(all, 0.0, Ink(Some(0.4), Some(0.05)));
                p.rect(
                    [zf + 0.4, 1.6, zf + 1.5, 3.0],
                    0.05,
                    Ink(Some(0.5), Some(0.75)),
                );
                p.rect(
                    [zf + 0.2, 1.0, zf + 0.62, 1.84],
                    0.06,
                    Ink(Some(0.2), Some(0.0)),
                );
                driver_side(&mut p, zf + 1.22, 2.32);
            }
            VehicleModel::Tractor => {
                // Glass all round: through it, the dashboard, the driver.
                p.rect(all, 0.0, Ink(Some(0.5), Some(0.85)));
                p.rect([-0.5, 0.9, 1.6, 1.22], 0.0, Ink(Some(0.2), Some(0.0)));
                p.rect([-0.22, 1.0, 0.0, 1.72], 0.06, Ink(Some(0.2), Some(0.0)));
                driver_side(&mut p, 0.58, 2.12);
            }
            // (Behind a visor and a tinted screen: dark.)
            VehicleModel::Motorbike => p.rect(all, 0.0, Ink(Some(0.22), Some(0.0))),
            _ => {
                let Some(h) = s.house else {
                    // A van's cab.
                    let (z, y) = (s.lo[2] + 1.55, s.map(View::Side).lo[1] + 0.55 * y_top);
                    p.rect(all, 0.0, Ink(Some(0.42), Some(0.7)));
                    p.rect(
                        [z, y - 0.6, z + 0.35, y + 0.55],
                        0.12,
                        Ink(Some(0.5), Some(0.0)),
                    );
                    p.rect(
                        [z + 0.05, y + 0.5, z + 0.25, y + 0.8],
                        0.07,
                        Ink(Some(0.5), Some(0.0)),
                    );
                    return self.inside_front(front);
                };
                p.poly(&h.side(), 0.09, Ink(Some(0.45), Some(1.0)));
                let y = h.foot[3];
                let up = h.top[3] - y;
                let len = h.foot[1] - h.foot[0];
                for k in [0.36, 0.68] {
                    let z = h.foot[0] + k * len;
                    let seat = Ink(Some(0.55), Some(0.0));
                    p.poly(
                        &[
                            [z, y - 0.4],
                            [z + 0.3, y - 0.4],
                            [z + 0.42, y + 0.50 * up],
                            [z + 0.22, y + 0.50 * up],
                        ],
                        0.0,
                        seat,
                    );
                    p.rect(
                        [z + 0.25, y + 0.42 * up, z + 0.41, y + 0.80 * up],
                        0.05,
                        seat,
                    );
                }
                // The dashboard.
                p.rect(
                    [h.foot[0], y - 0.3, h.foot[0] + 0.24 * len, y + 0.10 * up],
                    0.08,
                    Ink(Some(0.25), Some(0.0)),
                );
            }
        }
        self.inside_front(front);
    }

    fn inside_front(&mut self, front: Map) {
        let s = self.s;
        let mut p = Pen {
            map: Map {
                cell: INSIDE_FRONT,
                ..front
            },
            layer: self.layer,
        };
        let all = p.all();
        match s.model {
            VehicleModel::Bus => {
                // The bus from its front to its rear window, the ceiling's
                // lights, the first seats; the driver at the left.
                p.rect(all, 0.0, Ink(Some(0.5), Some(0.0)));
                p.rect([-1.3, 1.2, -0.95, 2.45], 0.0, Ink(Some(0.5), Some(0.8)));
                p.rect([0.95, 1.2, 1.3, 2.45], 0.0, Ink(Some(0.5), Some(0.8)));
                p.rect([-0.42, 1.70, 0.42, 2.18], 0.05, Ink(Some(0.6), Some(0.9)));
                p.rect([-1.3, 2.42, 1.3, 3.2], 0.0, Ink(Some(0.72), Some(0.0)));
                for x in [-0.62, 0.55] {
                    p.rect([x, 2.44, x + 0.10, 3.0], 0.0, Ink(Some(1.0), Some(0.0)));
                }
                for (x, y) in [(0.36, 1.58), (0.82, 1.60), (-0.34, 1.52)] {
                    let seat = Ink(Some(0.36), Some(0.0));
                    p.rect([x - 0.2, 0.8, x + 0.2, y], 0.08, seat);
                }
                for x in [-0.24, 0.24] {
                    p.rect(
                        [x - 0.018, 0.9, x + 0.018, 2.5],
                        0.0,
                        Ink(Some(0.95), Some(0.0)),
                    );
                }
                driver_front(&mut p, -0.62, 1.98);
                p.rect([-1.3, 0.3, 1.3, 1.20], 0.05, Ink(Some(0.2), Some(0.0)));
                return;
            }
            VehicleModel::RigidLorry | VehicleModel::ArticulatedLorry => {
                p.rect(all, 0.0, Ink(Some(0.42), Some(0.03)));
                for x in [-1.25f32, 0.93] {
                    p.rect([x, 1.7, x + 0.32, 2.75], 0.04, Ink(Some(0.5), Some(0.85)));
                }
                let seat = Ink(Some(0.3), Some(0.0));
                p.rect([0.32, 1.2, 0.84, 2.22], 0.1, seat);
                p.rect([0.45, 2.15, 0.71, 2.42], 0.06, seat);
                driver_front(&mut p, -0.58, 2.33);
                p.rect([-1.3, 0.8, 1.3, 1.90], 0.05, Ink(Some(0.2), Some(0.0)));
                return;
            }
            VehicleModel::Tractor => {
                p.rect(all, 0.0, Ink(Some(0.5), Some(0.85)));
                driver_front(&mut p, 0.0, 2.12);
                p.rect([-0.30, 0.9, 0.30, 1.66], 0.08, Ink(Some(0.2), Some(0.0)));
                return;
            }
            VehicleModel::Motorbike => {
                p.rect(all, 0.0, Ink(Some(0.22), Some(0.0)));
                return;
            }
            _ => {}
        }
        let (y0, y1, w) = match (s.house, s.model) {
            (Some(h), _) => (h.foot[3], h.top[3], h.top[2]),
            (_, VehicleModel::Van) => (1.2, 2.3, 0.85),
            _ => (0.62 * s.hi[1], 0.92 * s.hi[1], 0.9),
        };
        let up = y1 - y0;
        p.rect(all, 0.0, Ink(Some(0.35), Some(0.35)));
        let seat = Ink(Some(0.55), Some(0.0));
        for x in [-0.5, 0.5] {
            p.rect(
                [x * w - 0.24, y0 - 0.5, x * w + 0.24, y0 + 0.45 * up],
                0.1,
                seat,
            );
            p.rect(
                [x * w - 0.12, y0 + 0.42 * up, x * w + 0.12, y0 + 0.72 * up],
                0.05,
                seat,
            );
        }
        p.rect(
            [-w * 1.2, y0 - 0.5, w * 1.2, y0 + 0.08 * up],
            0.05,
            Ink(Some(0.22), Some(0.0)),
        );
    }

    /// A car's lines (its windows, lamps and grille are the file's own
    /// parts).
    fn car(&mut self) {
        let s = self.s.clone();
        let Some(l) = s.lines else { return };
        let [a, b, c] = l.doors;
        let sill = l.nose[1];
        let saloon = s.model == VehicleModel::Saloon;
        {
            let mut p = self.view(View::Side);
            // Darker towards the ground: less sky reaches there.
            let all = p.all();
            p.shade(all, |_, y| {
                0.80 + 0.20 * ((y - sill) / 0.35).clamp(0.0, 1.0)
            });
            // The doors: from the sill up over the shoulder; the rear one
            // goes round the arch.
            let (low, top) = (sill + 0.035, l.belt + 0.03);
            p.gap(&[
                [a + 0.03, top],
                [a, l.crease],
                [a, low + 0.10],
                [a + 0.06, low],
                [b - 0.03, low],
                [b, low + 0.04],
                [b, top],
            ]);
            let r = l.arch + 0.035;
            let mut rear = vec![[b, low + 0.04], [b + 0.04, low], [c - r - 0.04, low]];
            for k in 0..=6 {
                let t = 0.12 + 0.95 * k as f32 / 6.0;
                rear.push([c - r * t.cos(), s.wheels[0][1] + r * t.sin()]);
            }
            let (z, y) = (rear[rear.len() - 1][0], rear[rear.len() - 1][1]);
            rear.push([z + 0.10, (y + 0.10).min(l.crease)]);
            rear.push([z + 0.13, top]);
            p.gap(&rear);
            // The shadow round the handles.
            for z in [b - 0.175, c - 0.20] {
                let y = l.crease + 0.030;
                p.rect([z - 0.085, y - 0.03, z + 0.085, y + 0.022], 0.02, SOFT_GAP);
            }
            // The wings' gaps to the bumpers, the filler flap.
            let f = -c - l.arch;
            p.gap(&[[f + 0.02, sill + 0.10], [f - 0.10, l.nose[3] - 0.01]]);
            let f = c + l.arch;
            p.gap(&[[f - 0.02, sill + 0.10], [f + 0.10, l.tail[3] - 0.01]]);
            p.frame(
                [c + 0.10, l.crease - 0.02, c + 0.25, l.crease + 0.10],
                0.03,
                0.008,
                GAP,
            );
        }
        {
            let mut p = self.view(View::Front);
            wipers(&mut p, l.belt - 0.02);
            // The bonnet's edge over the lamps, the grille, the opening
            // under the bumper with its fog lamps.
            let w = l.half * 0.93;
            p.gap(&[
                [-w, l.nose[4] + 0.02],
                [0.0, l.nose[4] + 0.03],
                [w, l.nose[4] + 0.02],
            ]);
            slats(
                &mut p,
                [-l.lamps[0], l.nose[3], l.lamps[0], l.nose[4]],
                0.030,
                true,
            );
            slats(
                &mut p,
                [-l.lamps[0], l.nose[1], l.lamps[0], l.nose[2]],
                0.040,
                true,
            );
            for x in [-0.80f32, 0.80] {
                let x = x * l.half;
                let y = 0.5 * (l.nose[1] + l.nose[2]);
                p.disc([x, y], 0.052, Ink(Some(0.25), Some(1.0)));
                p.disc([x, y], 0.036, Ink(Some(1.0), Some(0.0)));
            }
        }
        {
            let mut p = self.view(View::Rear);
            let w = l.lamps[1];
            // The tailgate or the boot lid between the lamps, its handle.
            let low = if saloon {
                l.tail[3] - 0.10
            } else {
                l.tail[2] + 0.02
            };
            p.gap(&[
                [-w - 0.02, l.tail[6]],
                [-w - 0.02, low + 0.05],
                [-w + 0.04, low],
                [w - 0.04, low],
                [w + 0.02, low + 0.05],
                [w + 0.02, l.tail[6]],
            ]);
            let y = l.tail[4] - 0.015;
            p.rect([-0.30, y, 0.30, y + 0.022], 0.005, GAP);
            // The bumper's lower part, reflectors at its ends.
            p.rect(
                [-w, l.tail[0], w, l.tail[1] + 0.05],
                0.03,
                Ink(Some(0.55), Some(1.0)),
            );
            if !saloon {
                p.line(
                    &[[0.0, l.belt + 0.09], [0.34, l.belt + 0.11]],
                    0.016,
                    Ink(Some(0.08), Some(0.0)),
                );
            }
        }
        // From above: the bonnet and its creases, the roof's seams.
        let mut p = self.view(View::Top);
        let nose = s.lo[2] + 0.24;
        let half = l.half;
        for x in [-1.0f32, 1.0] {
            p.gap(&[
                [l.foot[0] + 0.12, x * half * 0.90],
                [nose + 0.32, x * half * 0.88],
                [nose + 0.10, x * half * 0.76],
            ]);
            p.line(
                &[
                    [l.foot[0] + 0.05, x * half * 0.60],
                    [nose + 0.1, x * half * 0.42],
                ],
                0.03,
                Ink(Some(0.9), None),
            );
            let e = x * (l.roof_half - 0.09);
            p.line(
                &[[l.roof[0] + 0.14, e], [l.roof[1] - 0.10, e]],
                0.016,
                SOFT_GAP,
            );
        }
        // The vents before the windscreen; a glass roof on one shape.
        p.fill(
            [l.foot[0] - 0.1, -half, l.foot[0] + 0.3, half],
            Ink(Some(0.4), Some(1.0)),
            |z, x| (z - l.foot[0] - 0.26 * (x / half).powi(2)).abs() - 0.055,
        );
        if s.model == VehicleModel::Suv {
            let r = [l.roof[0] + 0.28, -0.42, l.roof[0] + 1.20, 0.42];
            p.rect(r, 0.05, Ink(Some(0.35), Some(1.0)));
            p.frame(r, 0.05, 0.014, GAP);
        }
        if saloon {
            // The boot lid's front gap.
            p.gap(&[
                [l.foot[1] + 0.06, -half * 0.70],
                [l.foot[1] + 0.09, 0.0],
                [l.foot[1] + 0.06, half * 0.70],
            ]);
        }
        // An aerial on the roof.
        p.rect(
            [l.roof[1] - 0.32, -0.03, l.roof[1] - 0.18, 0.03],
            0.02,
            Ink(Some(0.3), Some(1.0)),
        );
    }

    /// The van's lines (its sliding door and the gap between the rear doors
    /// are parts of the file: only the right side has the one).
    fn van(&mut self) {
        let s = self.s.clone();
        let Some(l) = s.lines else { return };
        let [a, b, c] = l.doors;
        {
            let mut p = self.view(View::Side);
            let all = p.all();
            p.shade(all, |_, y| 0.78 + 0.22 * ((y - 0.3) / 0.5).clamp(0.0, 1.0));
            // The cab door: down behind the windscreen's foot, back round
            // the wheel's arch to the sill.
            let (r, zc) = (l.arch + 0.05, -c);
            let hub = s.wheels[0][1];
            let mut door = vec![[zc - 0.02, l.belt + 0.02]];
            for k in 0..=6 {
                let t = std::f32::consts::FRAC_PI_2 * (1.0 - 0.94 * k as f32 / 6.0);
                door.push([zc + r * t.cos(), hub + r * t.sin()]);
            }
            door.extend([
                [a + 0.06, 0.40],
                [b - 0.02, 0.40],
                [b, 0.44],
                [b, 2.27],
                [l.roof[0] + 0.32, 2.27],
            ]);
            p.gap(&door);
            // The load space: a rubbing strip, pressed panels.
            for r in [
                [b + 0.10, 0.62, c - l.arch - 0.08, 0.73],
                [c + l.arch + 0.08, 0.62, 2.50, 0.73],
                [a + 0.04, 0.62, b - 0.04, 0.73],
            ] {
                p.rect(r, 0.02, Ink(Some(0.75), Some(1.0)));
            }
            for (a, b) in [(-0.68, 0.24), (0.54, 1.40), (1.56, 2.42)] {
                let r = [a, 1.42, b, 2.14];
                p.frame(r, 0.08, 0.018, Ink(Some(0.62), None));
                p.frame(
                    [r[0] + 0.02, r[1] - 0.02, r[2] + 0.02, r[3] - 0.02],
                    0.08,
                    0.012,
                    EDGE,
                );
            }
            p.gap(&[[b, 2.33], [2.52, 2.33]]);
        }
        {
            let mut p = self.view(View::Front);
            wipers(&mut p, l.nose[6] + 0.24);
            let w = l.half * 0.90;
            p.gap(&[
                [-w, l.nose[4] + 0.02],
                [0.0, l.nose[4] + 0.03],
                [w, l.nose[4] + 0.02],
            ]);
            slats(
                &mut p,
                [-l.lamps[0], l.nose[3], l.lamps[0], l.nose[4]],
                0.045,
                true,
            );
            slats(
                &mut p,
                [-l.lamps[0], l.nose[1], l.lamps[0], l.nose[2]],
                0.05,
                true,
            );
        }
        {
            let mut p = self.view(View::Rear);
            for x in [-1.0f32, 1.0] {
                p.frame(
                    [
                        (x * 0.80).min(0.08 * x),
                        1.40,
                        (x * 0.80).max(0.08 * x),
                        2.16,
                    ],
                    0.06,
                    0.016,
                    Ink(Some(0.6), None),
                );
            }
            p.gap(&[[-0.90, 2.31], [0.90, 2.31]]);
            p.gap(&[[-0.93, 0.56], [0.93, 0.56]]);
        }
        let mut p = self.view(View::Top);
        // The roof's ribs.
        for k in 0..6 {
            let z = -0.7 + 0.52 * k as f32;
            p.rect([z, -0.72, z + 0.05, 0.72], 0.02, EDGE);
            p.rect(
                [z + 0.05, -0.72, z + 0.09, 0.72],
                0.02,
                Ink(Some(0.66), None),
            );
        }
    }

    /// A lorry's cab from `zf` to `zb`, its roof at `top`.
    fn cab(&mut self, zf: f32, zb: f32, top: f32) {
        {
            let mut p = self.view(View::Side);
            p.shade([zf - 0.2, 0.0, zb, 1.2], |_, y| {
                0.72 + 0.28 * ((y - 0.5) / 0.6).clamp(0.0, 1.0)
            });
            // The door round its window, the panel behind it, its vent.
            let (a, b) = (zf + 0.58, zf + 1.49);
            p.gap(&[
                [a + 0.11, top - 0.37],
                [a, 1.74],
                [a, 1.19],
                [b, 1.19],
                [b, top - 0.37],
                [a + 0.11, top - 0.37],
            ]);
            p.gap(&[[b + 0.10, 1.05], [b + 0.10, top - 0.2]]);
            for k in 0..5 {
                let y = 1.35 + 0.07 * k as f32;
                p.rect([b + 0.24, y, zb - 0.12, y + 0.03], 0.01, GAP);
            }
        }
        // The front's flap over the grille.
        let mut p = self.view(View::Front);
        p.gap(&[[-1.12, 1.03], [-1.12, 1.75], [1.12, 1.75], [1.12, 1.03]]);
    }

    /// The doors at a load's back: the joint, their seals.
    fn load_doors(&mut self, y0: f32, y1: f32) {
        let mut p = self.view(View::Rear);
        p.rect([-0.012, y0, 0.012, y1 - 0.1], 0.0, GAP);
        for x in [-0.61, 0.61] {
            let r = [x - 0.57, y0 + 0.13, x + 0.57, y1 - 0.19];
            p.frame(r, 0.02, 0.022, SOFT_GAP);
        }
    }

    /// A box body of plywood panels in aluminium frames: the haulier's
    /// stripe (G) on its sides, two doors at the back.
    fn box_body(&mut self, z0: f32, z1: f32, y0: f32, y1: f32) {
        {
            let mut p = self.view(View::Side);
            stripe(&mut p, z0, z1, y0, y1);
            let n = 5;
            for k in 1..n {
                let z = z0 + (z1 - z0) * k as f32 / n as f32;
                p.gap(&[[z, y0], [z, y1]]);
                for j in 0..14 {
                    p.disc([z + 0.04, y0 + 0.15 + 0.18 * j as f32], 0.009, SOFT_GAP);
                }
            }
            frame_profile(&mut p, [z0, y0, z1, y1]);
        }
        self.load_doors(y0, y1);
    }

    /// The semi-trailer's curtains: cloth in soft folds between the poles,
    /// tightened by straps with buckles at the bottom.
    fn tarpaulin(&mut self) {
        // (Metres about the kingpin.)
        let (z0, z1, y0, y1) = (-1.6, 12.0, 0.05, 2.75);
        {
            let mut p = self.view(View::Side);
            stripe(&mut p, z0, z1, y0, y1);
            let step = 0.68;
            p.shade([z0, y0, z1, y1], |z, y| {
                let k = ((z - z0) / step).fract();
                // Bulged between the straps, slack at the top.
                let fold = (std::f32::consts::TAU * (z * 2.1 + 0.35 * (y * 1.7 + z).sin())).sin();
                let pole = (std::f32::consts::TAU * z / 3.4).cos();
                (0.93 + 0.10 * (std::f32::consts::PI * k).sin())
                    * (1.0 + 0.035 * fold * (0.4 + y / y1) + 0.02 * pole)
            });
            let n = ((z1 - z0) / step) as usize;
            for k in 0..=n {
                let z = z0 + step * k as f32;
                p.rect(
                    [z - 0.022, y0, z + 0.022, y0 + 0.75],
                    0.0,
                    Ink(Some(0.35), Some(0.0)),
                );
                p.rect(
                    [z - 0.03, y0 + 0.22, z + 0.03, y0 + 0.34],
                    0.01,
                    Ink(Some(0.95), Some(0.0)),
                );
                p.rect([z - 0.012, y0 + 0.25, z + 0.012, y0 + 0.31], 0.0, GAP);
            }
            p.rect([z0, y0, z1, y0 + 0.10], 0.0, Ink(Some(0.42), Some(0.0)));
            p.rect([z0, y1 - 0.10, z1, y1], 0.0, Ink(Some(0.66), Some(0.0)));
            p.gap(&[[z0, y1 - 0.11], [z1, y1 - 0.11]]);
            for z in [z0 + 0.06, z1 - 0.06] {
                p.rect(
                    [z - 0.06, y0, z + 0.06, y1],
                    0.0,
                    Ink(Some(0.62), Some(0.0)),
                );
            }
        }
        self.load_doors(y0, y1);
    }

    fn bus(&mut self) {
        let s = self.s.clone();
        {
            let mut p = self.view(View::Side);
            // The operator's second colour sweeps up to the back.
            p.fill(p.all(), OTHER, |z, y| {
                y - (0.62 + 0.012 * (z + 5.7).powi(2))
            });
            p.fill(p.all(), Ink(Some(0.9), Some(0.0)), |z, y| {
                (y - (0.67 + 0.012 * (z + 5.7).powi(2))).abs() - 0.02
            });
            // (The windows are glass there.)
            p.rect([-5.2, 1.28, 5.98, 2.62], 0.0, OWN);
            let all = p.all();
            p.shade(all, |_, y| 0.74 + 0.26 * ((y - 0.35) / 0.6).clamp(0.0, 1.0));
            // The flaps along the skirt, the rail over the windows.
            for z in [-2.3, -1.15, 1.75, 2.35, 3.7, 4.65, 5.6] {
                p.gap(&[[z, 0.38], [z, 1.14]]);
            }
            p.gap(&[[-5.1, 0.90], [6.0, 0.90]]);
            p.gap(&[[-5.1, 1.20], [6.0, 1.20]]);
            p.gap(&[[-5.1, 2.72], [6.0, 2.72]]);
        }
        {
            let mut p = self.view(View::Front);
            p.gap(&[[-1.2, 0.965], [1.2, 0.965]]);
            p.gap(&[[-0.62, 0.36], [-0.62, 0.965]]);
            p.gap(&[[0.62, 0.36], [0.62, 0.965]]);
        }
        {
            let mut p = self.view(View::Rear);
            p.fill(p.all(), OTHER, |_, y| y - 1.72);
            p.frame([-0.90, 0.76, 0.90, 1.70], 0.05, 0.014, GAP);
        }
        let mut p = self.view(View::Top);
        for z in [-3.9, 0.95] {
            p.frame([z, -0.45, z + 0.8, 0.45], 0.05, 0.03, GAP);
        }
        p.shade([s.lo[2], -1.3, s.hi[2], 1.3], |z, _| {
            0.95 + 0.05 * (z * 5.0).cos()
        });
    }

    fn motorbike(&mut self) {
        let wheels = self.s.wheels.clone();
        let mut p = self.view(View::Side);
        // A wide and a thin stripe along the tank and round the tail.
        for (y0, w) in [(0.905, 0.024), (0.878, 0.006)] {
            p.fill([-0.40, 0.8, 0.11, 1.0], OTHER, |z, y| {
                (y - (y0 - 0.16 * (z + 0.2) * (z + 0.2) - 0.05 * z)).abs() - 0.5 * w
            });
        }
        p.fill([0.52, 0.76, 0.92, 0.9], OTHER, |z, y| {
            (y - (0.790 + 0.12 * (z - 0.52))).abs() - 0.007
        });
        // The tank's seam, the side panel's fastener.
        p.gap(&[[-0.36, 0.785], [0.10, 0.795]]);
        p.disc([0.30, 0.655], 0.009, GAP);
        // Bolts round the engine's covers, on the right and on the left.
        for (c, r, n) in [([-0.01, 0.317], 0.083, 9), ([-0.13, 0.330], 0.066, 7)] {
            for k in 0..n {
                let (s, co) = (std::f32::consts::TAU * k as f32 / n as f32).sin_cos();
                p.disc([c[0] + r * co, c[1] + r * s], 0.006, GAP);
            }
        }
        // The front discs' holes (the rear one's would lie on the silencer).
        for [z, y, _] in wheels.into_iter().filter(|w| w[0] < 0.0) {
            for (r, n) in [(0.120, 22), (0.142, 26)] {
                for k in 0..n {
                    let (s, co) = (std::f32::consts::TAU * k as f32 / n as f32).sin_cos();
                    p.disc([z + r * co, y + r * s], 0.0052, GAP);
                }
            }
        }
        // The seat's seam and piping.
        p.line(
            &[[0.10, 0.822], [0.40, 0.826], [0.72, 0.868]],
            0.006,
            Ink(Some(1.0), None),
        );
        let mut p = self.view(View::Top);
        // The seat's quilting.
        for k in 0..6 {
            let z = 0.20 + 0.09 * k as f32;
            p.line(&[[z, -0.13], [z, 0.13]], 0.008, SOFT_GAP);
        }
    }

    fn tractor(&mut self) {
        {
            // The bonnet: vents under a seam that rises with it, its rear
            // part fixed.
            let mut p = self.view(View::Side);
            slats(&mut p, [-1.95, 0.88, -1.15, 1.14], 0.05, true);
            slats(&mut p, [-0.95, 0.88, -0.42, 1.22], 0.05, true);
            p.gap(&[[-2.16, 1.21], [-0.24, 1.38]]);
            p.gap(&[[-1.05, 0.74], [-1.05, 1.56]]);
        }
        let mut p = self.view(View::Top);
        p.gap(&[[-2.1, 0.0], [-0.24, 0.0]]);
        p.frame([0.25, -0.36, 1.0, 0.36], 0.05, 0.02, GAP);
    }
}

/// The inside of a bus from its side: the windows opposite, the ceiling and
/// its light, seats in rows with a few people, the poles, the driver.
fn bus_inside(p: &mut Pen) {
    let all = p.all();
    p.rect(all, 0.0, Ink(Some(0.55), Some(0.0)));
    for k in 0..8 {
        let z = -4.9 + 1.34 * k as f32;
        p.rect([z, 1.34, z + 1.24, 2.48], 0.04, Ink(Some(0.5), Some(0.9)));
    }
    p.rect([-6.0, 2.56, 6.6, 3.3], 0.0, Ink(Some(0.75), Some(0.0)));
    p.rect([-4.2, 2.60, 5.8, 2.66], 0.0, Ink(Some(1.0), Some(0.0)));
    p.rect([-6.0, 0.0, 6.6, 0.62], 0.0, Ink(Some(0.3), Some(0.0)));
    let seat = Ink(Some(0.33), Some(0.0));
    for k in 0..12 {
        let z = -3.35 + 0.78 * k as f32;
        // The room for prams at the middle door.
        if (-0.3..1.5).contains(&z) {
            continue;
        }
        p.poly(
            &[
                [z, 0.8],
                [z + 0.12, 0.8],
                [z + 0.22, 1.72],
                [z + 0.13, 1.72],
            ],
            -0.03,
            seat,
        );
        p.rect([z - 0.42, 0.72, z + 0.1, 0.86], 0.04, seat);
        if k % 3 == 1 || k == 11 {
            let y = 1.82 + 0.05 * (k % 2) as f32;
            person(p, z - 0.02, y, 0.35 + 0.09 * (k % 4) as f32);
        }
    }
    let rail = Ink(Some(0.95), Some(0.0));
    for z in [-3.75, -1.0, 0.1, 1.2, 3.4, 5.2] {
        p.rect([z, 0.6, z + 0.035, 2.6], 0.0, rail);
    }
    p.rect([-3.75, 2.28, 5.7, 2.31], 0.0, rail);
    p.rect([-3.95, 0.6, -3.88, 2.35], 0.0, Ink(Some(0.3), Some(0.0)));
    driver_side(p, -4.45, 1.98);
}

const HAIR: Ink = Ink(Some(0.18), Some(0.0));
const FACE: Ink = Ink(Some(0.56), Some(0.0));

/// Somebody sitting, facing the front: the head at (`z`, `y`), the clothes
/// `shirt` bright.
fn person(p: &mut Pen, z: f32, y: f32, shirt: f32) {
    let cloth = Ink(Some(shirt), Some(0.0));
    p.poly(
        &[
            [z - 0.13, y - 0.75],
            [z + 0.15, y - 0.75],
            [z + 0.13, y - 0.22],
            [z - 0.06, y - 0.20],
        ],
        -0.03,
        cloth,
    );
    p.line(&[[z + 0.02, y - 0.22], [z, y - 0.08]], 0.09, FACE);
    p.disc([z + 0.012, y + 0.02], 0.112, HAIR);
    p.disc([z - 0.028, y - 0.012], 0.088, FACE);
}

/// A driver from the side at their wheel, the head at (`z`, `y`).
fn driver_side(p: &mut Pen, z: f32, y: f32) {
    let seat = Ink(Some(0.28), Some(0.0));
    p.rect([z + 0.10, y - 0.95, z + 0.27, y - 0.06], 0.06, seat);
    p.rect([z + 0.13, y - 0.10, z + 0.23, y + 0.10], 0.04, seat);
    person(p, z, y, 0.6);
    let arm = [
        [z + 0.03, y - 0.30],
        [z - 0.15, y - 0.52],
        [z - 0.42, y - 0.44],
    ];
    p.line(&arm, 0.095, Ink(Some(0.52), Some(0.0)));
    p.disc([z - 0.44, y - 0.43], 0.045, FACE);
    p.line(
        &[[z - 0.60, y - 0.62], [z - 0.40, y - 0.34]],
        0.03,
        Ink(Some(0.12), Some(0.0)),
    );
}

/// A driver from the front at their wheel, the head at (`x`, `y`).
fn driver_front(p: &mut Pen, x: f32, y: f32) {
    let seat = Ink(Some(0.28), Some(0.0));
    p.rect([x - 0.26, y - 1.0, x + 0.26, y - 0.10], 0.1, seat);
    p.rect([x - 0.13, y - 0.14, x + 0.13, y + 0.14], 0.05, seat);
    let shirt = Ink(Some(0.6), Some(0.0));
    p.rect([x - 0.21, y - 1.0, x + 0.21, y - 0.17], 0.1, shirt);
    for s in [-1.0, 1.0] {
        let arm = [
            [x + 0.20 * s, y - 0.27],
            [x + 0.29 * s, y - 0.50],
            [x + 0.17 * s, y - 0.56],
        ];
        p.line(&arm, 0.1, Ink(Some(0.52), Some(0.0)));
    }
    p.line(&[[x, y - 0.20], [x, y - 0.06]], 0.1, FACE);
    // The open collar.
    p.line(
        &[[x - 0.07, y - 0.17], [x, y - 0.26], [x + 0.07, y - 0.17]],
        0.03,
        Ink(Some(0.4), Some(0.0)),
    );
    p.disc([x, y + 0.025], 0.125, HAIR);
    p.fill([x - 0.1, y - 0.13, x + 0.1, y + 0.08], FACE, |a, b| {
        ((a - x) / 0.8).hypot(b - (y - 0.02)) - 0.10
    });
    p.ring([x, y - 0.66], 0.20, 0.03, Ink(Some(0.12), Some(0.0)));
    for s in [-1.0, 1.0] {
        p.disc([x + 0.18 * s, y - 0.57], 0.045, FACE);
    }
}

/// The aluminium profile round a box body and its corner castings.
fn frame_profile(p: &mut Pen, r: Box2) {
    let w = 0.09;
    for q in [
        [r[0], r[1], r[2], r[1] + w],
        [r[0], r[3] - w, r[2], r[3]],
        [r[0], r[1], r[0] + w, r[3]],
        [r[2] - w, r[1], r[2], r[3]],
    ] {
        p.rect(q, 0.0, Ink(Some(0.62), Some(0.0)));
    }
    p.frame(
        [r[0] + w, r[1] + w, r[2] - w, r[3] - w],
        0.0,
        0.012,
        SOFT_GAP,
    );
}

/// A made-up haulier's stripes over a cargo body's side: two slanted bands.
fn stripe(p: &mut Pen, z0: f32, z1: f32, y0: f32, y1: f32) {
    let len = z1 - z0;
    let slant = 0.55;
    for (at, w) in [(0.60, 0.085), (0.72, 0.03)] {
        p.fill([z0, y0, z1, y1], OTHER, |z, y| {
            (z - z0 - at * len + slant * (y - y0)).abs() - 0.5 * w * len
        });
    }
}

/// Two wipers at the foot of a windscreen, `y` high.
fn wipers(p: &mut Pen, y: f32) {
    for (x, d) in [(-0.60, 0.55), (0.02, 0.5)] {
        p.line(
            &[[x, y + 0.035], [x + d, y + 0.085]],
            0.014,
            Ink(Some(0.08), Some(0.0)),
        );
    }
}

/// Louvres or a grille: slats `step` apart in `r`; `black`: on paint they are
/// black plastic.
fn slats(p: &mut Pen, r: Box2, step: f32, black: bool) {
    p.rect(r, 0.02, Ink(Some(0.5), black.then_some(1.0)));
    let n = ((r[3] - r[1]) / step) as usize;
    for k in 0..n {
        let y = r[1] + step * (k as f32 + 0.2);
        p.rect(
            [r[0] + 0.02, y, r[2] - 0.02, y + 0.45 * step],
            0.0,
            Ink(Some(0.12), None),
        );
        p.rect(
            [r[0] + 0.02, y + 0.5 * step, r[2] - 0.02, y + 0.65 * step],
            0.0,
            Ink(Some(1.0), None),
        );
    }
}

/// Noise that repeats in the unit square: `n` cells a side.
fn tiling(seed: u32, n: u32, x: f32, y: f32) -> f32 {
    let (fx, fy) = (x * n as f32, y * n as f32);
    let (ix, iy) = (fx.floor(), fy.floor());
    let at = |i: f32, k: f32| {
        let (i, k) = (
            (i as i32).rem_euclid(n as i32) as u32,
            (k as i32).rem_euclid(n as i32) as u32,
        );
        (super::look::mix(i.wrapping_mul(7919) ^ k.wrapping_mul(104_729), seed) & 0xFFFF) as f32
            / 65535.0
    };
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (tx, ty) = (s(fx - ix), s(fy - iy));
    let a = at(ix, iy) + (at(ix + 1.0, iy) - at(ix, iy)) * tx;
    let b = at(ix, iy + 1.0) + (at(ix + 1.0, iy + 1.0) - at(ix, iy + 1.0)) * tx;
    a + (b - a) * ty
}

fn wheel(p: &mut Pen, kind: usize) {
    use std::f32::consts::TAU;
    // The sidewall: ribs and a scuffed shoulder.
    p.each([-1.1, -1.1, 1.1, 1.1], |v, x, y| {
        let r = x.hypot(y);
        v[0] = if r > 0.62 {
            NEUTRAL + 0.10 * (r * 62.0).sin() + 0.30 * ((r - 0.9) / 0.1).clamp(0.0, 1.0)
        } else {
            NEUTRAL
        };
        v[1] = 0.0;
    });
    let hole = Ink(Some(0.12), Some(1.0));
    let spoke = |a: f32, r: f32| [r * a.cos(), r * a.sin()];
    match kind {
        // Five double spokes over the brake disc, five nuts.
        0 => {
            p.disc([0.0; 2], 0.545, hole);
            p.disc([0.0; 2], 0.40, Ink(Some(0.42), Some(0.6)));
            p.disc([0.0; 2], 0.22, hole);
            for k in 0..5 {
                let a = TAU * (k as f32 / 5.0 + 0.05);
                for d in [-0.17, 0.17] {
                    p.line(&[spoke(a + 2.2 * d, 0.13), spoke(a + d, 0.57)], 0.085, OWN);
                    p.line(
                        &[spoke(a + 2.2 * d, 0.15), spoke(a + d, 0.56)],
                        0.02,
                        Ink(Some(1.0), None),
                    );
                }
            }
            p.ring([0.0; 2], 0.585, 0.075, Ink(Some(0.92), Some(0.0)));
            p.ring([0.0; 2], 0.545, 0.012, SOFT_GAP);
            p.disc([0.0; 2], 0.15, OWN);
            for k in 0..5 {
                p.disc(spoke(TAU * k as f32 / 5.0, 0.105), 0.018, GAP);
            }
            p.disc([0.0; 2], 0.06, Ink(Some(0.6), None));
        }
        // A dished steel wheel: ten nuts, hand holes, the hub.
        1 => {
            p.each([-0.62, -0.62, 0.62, 0.62], |v, x, y| {
                let r = x.hypot(y);
                if r < 0.62 {
                    v[0] = 0.45 + 0.5 * ((r - 0.25) / 0.37).clamp(0.0, 1.0);
                }
            });
            for k in 0..8 {
                p.disc(spoke(TAU * k as f32 / 8.0, 0.44), 0.055, hole);
            }
            p.ring([0.0; 2], 0.56, 0.02, SOFT_GAP);
            p.disc([0.0; 2], 0.33, Ink(Some(0.7), Some(0.0)));
            for k in 0..10 {
                let c = spoke(TAU * k as f32 / 10.0, 0.27);
                p.disc(c, 0.033, Ink(Some(0.3), None));
                p.disc(c, 0.02, Ink(Some(1.0), None));
            }
            p.disc([0.0; 2], 0.17, Ink(Some(0.5), None));
            p.disc([0.0; 2], 0.12, Ink(Some(0.8), None));
        }
        // A tractor's deep disc.
        2 => {
            p.disc([0.0; 2], 0.53, Ink(Some(0.62), Some(0.0)));
            p.disc([0.0; 2], 0.40, Ink(Some(0.75), Some(0.0)));
            for k in 0..8 {
                p.disc(spoke(TAU * (k as f32 + 0.5) / 8.0, 0.46), 0.03, hole);
                p.disc(spoke(TAU * k as f32 / 8.0, 0.24), 0.025, GAP);
            }
            p.disc([0.0; 2], 0.13, Ink(Some(0.45), None));
        }
        // A motorbike's: its spokes and discs are shapes, only the tyre's wall
        // is drawn.
        _ => {
            p.ring([0.0; 2], 0.735, 0.012, SOFT_GAP);
            p.ring([0.0; 2], 0.86, 0.010, SOFT_GAP);
        }
    }
}

fn draw_common(layer: &mut Layer) {
    use common::*;
    let mut pen = |cell: Cell, lo: [f32; 2], hi: [f32; 2], f: &mut dyn FnMut(&mut Pen)| {
        f(&mut Pen {
            map: Map::new(cell, lo, hi),
            layer,
        });
    };
    for (k, c) in WHEELS.into_iter().enumerate() {
        pen(c, [-1.0; 2], [1.0; 2], &mut |p| wheel(p, k));
    }
    let (o, l) = ([0.0; 2], [1.0; 2]);
    // The tread (up: round the wheel, across: its width): three grooves and
    // the cuts between the blocks.
    pen(TREAD, o, l, &mut |p| {
        for x in [0.25, 0.5, 0.75] {
            p.rect(
                [x - 0.025, -0.2, x + 0.025, 1.2],
                0.0,
                Ink(Some(0.25), None),
            );
        }
        for k in 0..6 {
            let y = (k as f32 + 0.5) / 6.0;
            p.line(&[[0.0, y - 0.05], [0.22, y]], 0.025, SOFT_GAP);
            p.line(&[[1.0, y - 0.05], [0.78, y]], 0.025, SOFT_GAP);
            p.line(&[[0.3, y], [0.45, y + 0.04]], 0.02, SOFT_GAP);
            p.line(&[[0.55, y + 0.04], [0.7, y]], 0.02, SOFT_GAP);
        }
    });
    // A head lamp: a bright reflector, two round lenses in dark rings.
    pen(LENS_HEAD, [0.0; 2], [2.0, 1.0], &mut |p| {
        p.shade([-0.1, -0.1, 2.1, 1.1], |_, y| 0.62 + 0.3 * y);
        for x in [0.55, 1.42] {
            p.disc([x, 0.5], 0.40, Ink(Some(0.3), None));
            p.disc([x, 0.5], 0.33, Ink(Some(0.95), None));
            p.ring([x, 0.5], 0.2, 0.03, Ink(Some(0.7), None));
            p.disc([x, 0.5], 0.13, Ink(Some(1.0), None));
        }
        p.frame([0.0, 0.0, 2.0, 1.0], 0.08, 0.08, Ink(Some(0.2), None));
    });
    // Rear lenses: a fine grid over the bulbs, a reflector strip.
    pen(LENS_REAR, [0.0; 2], [2.0, 1.0], &mut |p| {
        p.each([-0.1, -0.1, 2.1, 1.1], |v, x, y| {
            let grid = (x * 50.0).sin().max((y * 50.0).sin());
            let bulb = (-((x - 0.7).powi(2) + (y - 0.5).powi(2)) * 5.0).exp();
            v[0] = 0.5 + 0.12 * grid + 0.35 * bulb;
        });
        p.rect([1.35, 0.1, 1.9, 0.9], 0.04, Ink(Some(0.42), None));
        p.frame([0.0, 0.0, 2.0, 1.0], 0.08, 0.07, Ink(Some(0.2), None));
    });
    pen(LENS_INDICATOR, [0.0; 2], [1.0; 2], &mut |p| {
        p.each([-0.1, -0.1, 1.1, 1.1], |v, x, y| {
            let bulb = (-((x - 0.5).powi(2) + (y - 0.5).powi(2)) * 8.0).exp();
            v[0] = 0.55 + 0.1 * (x * 60.0).sin() + 0.35 * bulb;
        });
        p.frame([0.0, 0.0, 1.0, 1.0], 0.08, 0.08, Ink(Some(0.25), None));
    });
    for (row, style) in PlateStyle::ALL.into_iter().enumerate() {
        for (col, text) in PLATE_TEXTS.into_iter().enumerate() {
            let shift = |c: Cell| {
                [
                    c[0] + col as f32 * c[2],
                    c[1] + row as f32 * c[3],
                    c[2],
                    c[3],
                ]
            };
            let (ground, ink) = match style {
                PlateStyle::Black => (0.05, Ink(Some(0.85), None)),
                _ => (0.85, Ink(Some(0.04), None)),
            };
            let band = style == PlateStyle::Band;
            // 520 x 110 mm.
            pen(shift(PLATE), o, [0.52, 0.11], &mut |p| {
                p.rect([-0.1, -0.1, 0.7, 0.3], 0.0, Ink(Some(ground), Some(0.0)));
                p.frame([0.004, 0.004, 0.516, 0.106], 0.01, 0.004, ink);
                let x = if band { 0.075 } else { 0.045 };
                if band {
                    p.rect(
                        [0.006, 0.006, 0.048, 0.104],
                        0.006,
                        Ink(Some(0.8), Some(1.0)),
                    );
                }
                p.text(text, [x, 0.02, 0.495, 0.09], 0.0125, ink);
            });
            // The motorbike's has two lines.
            pen(shift(PLATE_TWO), o, [0.2, 0.12], &mut |p| {
                p.rect([-0.1, -0.1, 0.4, 0.3], 0.0, Ink(Some(ground), Some(0.0)));
                p.frame([0.004, 0.004, 0.196, 0.116], 0.008, 0.004, ink);
                if band {
                    p.rect(
                        [0.006, 0.064, 0.03, 0.114],
                        0.004,
                        Ink(Some(0.8), Some(1.0)),
                    );
                }
                let (a, b) = text.split_once(' ').unwrap_or((text, ""));
                p.text(a, [0.055, 0.066, 0.155, 0.106], 0.009, ink);
                p.text(b, [0.03, 0.014, 0.17, 0.054], 0.009, ink);
            });
        }
    }
    // The destination in amber dots on black (R: how bright a dot is).
    pen(SIGN, o, [2.2, 0.18], &mut |p| {
        p.rect([-0.1, -0.1, 2.3, 0.3], 0.0, Ink(Some(0.0), Some(0.0)));
        p.text(
            SIGN_TEXT,
            [0.55, 0.03, 1.65, 0.15],
            0.024,
            Ink(Some(1.0), None),
        );
    });
    let px = layer.px;
    let e = NOISE_EDGE;
    let [u0, v0, w, h] = NOISE;
    for y in 0..px {
        for x in 0..px {
            let (u, v) = ((x as f32 + 0.5) / px as f32, (y as f32 + 0.5) / px as f32);
            if u < u0 || v < v0 || u >= u0 + w || v >= v0 + h {
                continue;
            }
            // 0 … 1 inside the edge, and on round it.
            let (a, b) = (
                ((u - u0 - e) / (w - 2.0 * e)).rem_euclid(1.0),
                ((v - v0 - e) / (h - 2.0 * e)).rem_euclid(1.0),
            );
            let patch =
                0.5 * tiling(1, 5, a, b) + 0.3 * tiling(2, 13, a, b) + 0.2 * tiling(3, 37, a, b);
            layer.data[y * px + x] = [
                ((patch - 0.5) * 1.6 + 0.5).clamp(0.0, 1.0),
                tiling(4, 113, a, b),
            ];
        }
    }
}

/// The smaller sizes stop where the cells would run into each other.
pub fn mips(px: usize) -> usize {
    (px.max(16).ilog2() as usize).saturating_sub(3)
}

/// The array's bytes: `px` a side, two bytes a texel, layer by layer, each
/// with its smaller sizes.
pub fn bytes(sheets: &[Sheet], px: usize) -> Vec<u8> {
    assert!(px.is_power_of_two());
    let mut out = Vec::with_capacity(LAYERS * px * px * 8 / 3);
    for k in 0..LAYERS {
        let mut layer = Layer {
            px,
            data: vec![[NEUTRAL, 0.0]; px * px],
        };
        if k == COMMON {
            draw_common(&mut layer);
        } else if let Some(s) = sheets.iter().find(|s| s.layer == k) {
            s.draw(&mut layer);
        }
        let (mut size, mut data) = (px, layer.data);
        for m in 0..mips(px) {
            if m > 0 {
                let half = size / 2;
                data = (0..half * half)
                    .map(|i| {
                        let (x, y) = (2 * (i % half), 2 * (i / half));
                        let t = |dx: usize, dy: usize| data[(y + dy) * size + x + dx];
                        let (a, b, c, d) = (t(0, 0), t(1, 0), t(0, 1), t(1, 1));
                        [0, 1].map(|c2: usize| 0.25 * (a[c2] + b[c2] + c[c2] + d[c2]))
                    })
                    .collect();
                size = half;
            }
            out.extend(
                data.iter()
                    .flatten()
                    .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8),
            );
        }
    }
    out
}

/// The memory of the array at `px` a side.
pub fn memory(px: usize) -> usize {
    (0..mips(px))
        .map(|m| (px >> m) * (px >> m) * 2)
        .sum::<usize>()
        * LAYERS
}

/// The sheets of all models.
pub fn sheets() -> Vec<Sheet> {
    let mut out = Vec::with_capacity(LAYERS - 1);
    for id in VehicleModel::ALL {
        let model = ocw_assets::shipped::model(id.id());
        out.push(Sheet::new(id, &model, false));
        if id == VehicleModel::ArticulatedLorry {
            out.push(Sheet::new(id, &model, true));
        }
    }
    out
}

/// A place in a cell from 0 to 1 each way (up is up).
pub fn in_cell(cell: Cell, a: f32, b: f32) -> [f32; 2] {
    Map::unit(cell).uv(a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plate_is_never_a_real_pattern() {
        for t in PLATE_TEXTS {
            assert!(!could_be_real(t), "{t}");
            // Every letter and digit of it can be drawn.
            assert!(t.chars().all(|c| c == ' ' || !glyph(c).is_empty()), "{t}");
        }
        // What people have: Germany, Spain, Andorra, Liechtenstein,
        // Switzerland, Austria.
        for t in [
            "KA AB 123",
            "OC W 417",
            "1234 BCD",
            "A 1234",
            "FL 12345",
            "ZH 12345",
            "OCW 417",
        ] {
            assert!(could_be_real(t), "{t}");
        }
        assert_eq!(PlateStyle::of(47.14, 9.52), PlateStyle::Black);
        assert_eq!(PlateStyle::of(48.5, 8.2), PlateStyle::Band);
        assert_eq!(PlateStyle::of(28.3, -16.5), PlateStyle::Band);
        assert_eq!(PlateStyle::of(47.4, 8.5), PlateStyle::Plain);
    }

    #[test]
    fn the_cells_do_not_overlap() {
        let over = |a: Cell, b: Cell| {
            let e = 1e-6;
            a[0] + e < b[0] + b[2]
                && b[0] + e < a[0] + a[2]
                && a[1] + e < b[1] + b[3]
                && b[1] + e < a[1] + a[3]
        };
        let model: Vec<Cell> = View::ALL
            .iter()
            .map(|v| v.cell())
            .chain([INSIDE_SIDE, INSIDE_FRONT])
            .collect();
        use common::*;
        let grid = |c: Cell, rows: f32| [c[0], c[1], 4.0 * c[2], rows * c[3]];
        let shared: Vec<Cell> = WHEELS
            .into_iter()
            .chain([
                TREAD,
                LENS_HEAD,
                LENS_REAR,
                LENS_INDICATOR,
                BLANK,
                grid(PLATE, 3.0),
                grid(PLATE_TWO, 3.0),
                SIGN,
                NOISE,
            ])
            .collect();
        for set in [model, shared] {
            for (i, a) in set.iter().enumerate() {
                assert!(a[0] + a[2] <= 1.0 && a[1] + a[3] <= 1.0, "{a:?}");
                for b in &set[i + 1..] {
                    assert!(!over(*a, *b), "{a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn every_model_has_its_picture() {
        let sheets = sheets();
        let layers: Vec<usize> = sheets.iter().map(|s| s.layer).collect();
        assert_eq!(layers.len(), LAYERS - 1);
        assert!(!LAYERS.is_multiple_of(6), "a cube map on WebGL 2");
        let px = 256;
        let data = bytes(&sheets, px);
        assert_eq!(data.len(), memory(px));
        let layer = data.len() / LAYERS;
        for s in &sheets {
            let d = &data[s.layer * layer..][..px * px * 2];
            let neutral = (NEUTRAL * 255.0).round() as u8;
            let drawn = d
                .chunks(2)
                .filter(|t| t[0].abs_diff(neutral) > 12 || t[1] > 12)
                .count();
            assert!(drawn > px * px / 20, "{:?}: {drawn} texels drawn", s.model);
            // The corner of the model lies in its cell.
            for v in View::ALL {
                let c = v.cell();
                for p in [s.lo, s.hi] {
                    let [a, b] = s.uv(v, p);
                    assert!(a >= c[0] && a <= c[0] + c[2] && b >= c[1] && b <= c[1] + c[3]);
                }
            }
        }
        // The same picture each time.
        assert!(data == bytes(&sheets, px));
    }

    /// The lines come from the shape: a car's front door ends at the pillar
    /// between its windows, and nothing is drawn as a frame on the glass.
    #[test]
    fn a_wheel_housing_shows_no_lamps() {
        for s in sheets().iter().filter(|s| s.lines.is_some()) {
            // The rear housing's wall looks forward like the bumper does.
            let [z, y, r] = s
                .wheels
                .iter()
                .copied()
                .fold([0.0; 3], |a, w| if w[0] > a[0] { w } else { a });
            let wall = [0.8, y, z + r * 1.1];
            assert_eq!(s.view_at([0.0, 0.0, -1.0], false, wall), View::Side);
            let bumper = [0.8, y, s.lo[2] + 0.1];
            assert_eq!(s.view_at([0.0, 0.0, -1.0], false, bumper), View::Front);
        }
    }

    #[test]
    fn a_cars_door_gaps_are_at_its_pillar() {
        let sheets = sheets();
        let px = 1024;
        let data = bytes(&sheets, px);
        let layer = data.len() / LAYERS;
        for s in sheets.iter().filter(|s| s.house.is_some()) {
            let h = s.house.unwrap();
            let l = s.lines.unwrap();
            let g = |z: f32, y: f32| {
                let [u, v] = s.uv(View::Side, [0.0, y, z]);
                let (x, y) = ((u * px as f32) as usize, (v * px as f32) as usize);
                &data[s.layer * layer + 2 * (y * px + x)..][..2]
            };
            let [a, b, _] = l.doors;
            let y = 0.5 * (l.nose[1] + l.crease);
            assert!(g(b, y)[0] < 80, "{:?}: the gap at the pillar", s.model);
            assert!(g(0.5 * (a + b), y)[0] > 150, "{:?}: the door", s.model);
            // The pillar of the file is there too, between two windows.
            assert!(h.foot[0] < b && b < h.foot[1], "{:?}", s.model);
            let mid = 0.5 * (h.foot[3] + h.top[3]);
            for z in [b - 0.4, b + 0.5] {
                assert!(g(z, mid)[1] < 50, "{:?}: a clear window", s.model);
            }
        }
    }
    /// Somebody drives the heavy ones: a face behind the windscreen, at the
    /// left, and beside them glass one can see through.
    #[test]
    fn a_driver_sits_behind_the_windscreen() {
        let sheets = sheets();
        let px = 512;
        let data = bytes(&sheets, px);
        let layer = data.len() / LAYERS;
        for (m, x, y) in [
            (VehicleModel::Bus, -0.62, 1.94),
            (VehicleModel::RigidLorry, -0.58, 2.29),
            (VehicleModel::ArticulatedLorry, -0.58, 2.29),
            (VehicleModel::Tractor, 0.0, 2.08),
        ] {
            let s = sheets.iter().find(|s| s.model == m).unwrap();
            let r = |x: f32, y: f32| {
                let m = Map {
                    cell: INSIDE_FRONT,
                    ..s.map(View::Front)
                };
                let [u, v] = m.uv(x, y);
                let (x, y) = ((u * px as f32) as usize, (v * px as f32) as usize);
                data[s.layer * layer + 2 * (y * px + x)]
            };
            assert!(r(x, y) > 125, "{m:?}: a face, {}", r(x, y));
            assert!(r(x, y - 0.93) < 90, "{m:?}: the dashboard");
        }
    }
}
