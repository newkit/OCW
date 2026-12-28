//! Draws the sheets of shutters and doors (see [`super`]): each piece as a
//! relief in metres (frames, slats, panels, boards, hinges, handles), from
//! which its normals and the shade in its corners follow, with wood grain
//! under the paint. The same input gives the same picture: seeded noise,
//! `f64`, no time.

use super::{BARE, CELLS, COLUMNS, GUTTER, NEUTRAL, ROWS, SHEET_IDS, cells};
use crate::convert::Plane;
use crate::plantbake::canvas::{fbm, hash, smooth};

/// Version of the drawing: a change makes the sheets again.
pub const VERSION: u32 = 1;
/// Texels of a whole sheet as it is drawn; every size the library and the
/// browser's sets have divides it.
const DRAWN_PX: usize = 3072;
const CELL_W: usize = DRAWN_PX / COLUMNS;
const CELL_H: usize = DRAWN_PX / ROWS;
/// The steepest slope a normal shows.
const STEEPEST: f64 = 1.6;

/// What `own_work` says in `assets/materials.toml`.
pub fn own_work() -> String {
    format!("ocw-assets joinery, version {VERSION}")
}

/// A place of a piece.
#[derive(Clone, Copy)]
struct Spot {
    /// Height over the frame's face (m).
    h: f64,
    /// Lightness: of the paint (1: a plain face), or a bare place's colour.
    g: f64,
    rough: f64,
    bare: bool,
}

const PLAIN: Spot = Spot {
    h: 0.0,
    g: 1.0,
    rough: 0.62,
    bare: false,
};

/// Left, top, right, bottom (m, y down).
type Rect = [f64; 4];

/// How far inside the rectangle (negative: outside).
fn inside(r: Rect, x: f64, y: f64) -> f64 {
    (x - r[0]).min(r[2] - x).min(y - r[1]).min(r[3] - y)
}

/// Wood grain, about −1 … 1, along `along` (m).
fn grain(along: f64, across: f64, seed: u64) -> f64 {
    // The noise tiles after 4 m along and 1 m across.
    2.0 * fbm(along / 4.0, across, (6, 48), seed) - 1.0
}

impl Spot {
    fn wood(mut self, along: f64, across: f64, seed: u64) -> Self {
        let n = grain(along, across, seed);
        self.g *= 1.0 + 0.13 * n;
        self.h += 0.0003 * n;
        self.rough += 0.05 * n;
        self
    }

    /// Black iron.
    fn iron(mut self, h: f64) -> Self {
        self.h = h;
        self.g = 0.16;
        self.rough = 0.55;
        self
    }

    fn steel(h: f64) -> Self {
        Self {
            h,
            g: 0.42,
            rough: 0.16,
            bare: true,
        }
    }

    /// A pane in a recess, `d` m from its edge; its bead catches light.
    fn glass(d: f64) -> Self {
        if d < 0.010 {
            return Self {
                h: -0.004 * smooth(d / 0.010),
                ..PLAIN
            };
        }
        Self {
            h: -0.012,
            g: 0.045,
            rough: 0.12,
            bare: true,
        }
    }
}

/// A raised panel in its groove, `d` m inside the frame's opening.
fn panel(d: f64) -> Spot {
    let down = -0.012 * smooth(d / 0.004);
    let up = 0.011 * smooth((d - 0.012) / 0.032);
    // Little light gets into the groove; without the sun on it the relief
    // alone would not show.
    let groove = 1.0 - smooth((d - 0.009) / 0.009);
    Spot {
        h: down + up,
        g: 1.0 - 0.45 * groove,
        ..PLAIN
    }
}

/// Upright boards of `width` m: the joints' depth and each board's tone.
fn boards(x: f64, y: f64, width: f64, seed: u64) -> Spot {
    let i = (x / width).floor();
    let to_joint = (x - i * width).min((i + 1.0) * width - x);
    let tone = 0.90 + 0.20 * hash(i as i64, 5, seed);
    let mut s = Spot {
        h: -0.006 * (1.0 - smooth(to_joint / 0.006)),
        g: tone,
        ..PLAIN
    };
    if to_joint < 0.0025 {
        s.g *= 0.35;
    }
    s.wood(y, x + 0.37 * i, seed + 1)
}

/// A strap hinge from the hinge side, `length` m long at height `at`.
fn strap(x: f64, y: f64, at: f64, length: f64, under: f64) -> Option<Spot> {
    let taper = 0.022 * (1.0 - 0.45 * (x / length).clamp(0.0, 1.0));
    let d = (taper - (y - at).abs()).min(length - x);
    if d <= 0.0 {
        return None;
    }
    let nail = ((x / 0.11).fract() - 0.5) * 0.11;
    let r = (nail * nail + (y - at) * (y - at)).sqrt();
    let dome = 0.004 * (1.0 - (r / 0.007).min(1.0).powi(2));
    Some(PLAIN.iron(under + 0.005 * smooth(d / 0.003) + dome))
}

/// A lever on its plate; `x` of the plate's middle.
fn lever(x: f64, y: f64, at: (f64, f64)) -> Option<Spot> {
    let (dx, dy) = (x - at.0, y - at.1);
    if inside([-0.115, -0.011, 0.012, 0.011], dx, dy) > 0.0 {
        let round = 1.0 - (dy / 0.011).powi(2);
        return Some(Spot::steel(0.030 + 0.010 * round.max(0.0).sqrt()));
    }
    (inside([-0.020, -0.045, 0.020, 0.170], dx, dy) > 0.0).then(|| Spot::steel(0.006))
}

/// An iron ring handle.
fn ring(x: f64, y: f64, at: (f64, f64)) -> Option<Spot> {
    let (dx, dy) = (x - at.0, y - at.1);
    let r = (dx * dx + dy * dy).sqrt();
    let round = 1.0 - ((r - 0.045) / 0.008).powi(2);
    if round > 0.0 {
        return Some(PLAIN.iron(0.012 + 0.008 * round.sqrt()));
    }
    let boss = (dx * dx + (dy + 0.045).powi(2)).sqrt();
    (boss < 0.022).then(|| PLAIN.iron(0.012 * (1.0 - (boss / 0.022).powi(2)).sqrt()))
}

/// Openings in a frame `at` (rails between them are the frame itself).
fn opening(at: &[Rect], x: f64, y: f64) -> Option<(usize, f64)> {
    at.iter()
        .map(|r| inside(*r, x, y))
        .enumerate()
        .find(|(_, d)| *d > 0.0)
}

/// The frame's own wood: rails run across, stiles upright, with a fine
/// joint where they meet.
fn frame(x: f64, y: f64, stile: f64, w: f64, seed: u64) -> Spot {
    let d = (x - stile).min(w - stile - x);
    let mut s = if d > 0.0 {
        PLAIN.wood(x, y, seed)
    } else {
        PLAIN.wood(y, x, seed + 9)
    };
    if d.abs() < 0.0012 {
        s.g *= 0.72;
    }
    s
}

// --- Shutters: a leaf of 0.5 × 1.25 m ---------------------------------------

const SHUTTER_M: (f64, f64) = (0.5, 1.25);

fn louvred(x: f64, y: f64) -> Spot {
    const STILE: f64 = 0.052;
    let fields = [
        [STILE, 0.062, 0.5 - STILE, 0.575],
        [STILE, 0.640, 0.5 - STILE, 1.165],
    ];
    let Some((k, d)) = opening(&fields, x, y) else {
        return frame(x, y, STILE, 0.5, 21);
    };
    let [_, top, _, bottom] = fields[k];
    let n = ((bottom - top) / 0.047).round();
    let at = (y - top) / (bottom - top) * n;
    let (i, t) = (at.floor(), at.fract());
    // Each slat leans out towards its lower edge; the next one hides
    // behind that edge.
    let edge = smooth((t - 0.90) / 0.10);
    let mut s = Spot {
        h: -0.017 + 0.014 * t * (1.0 - edge) - 0.004 * edge,
        ..PLAIN
    };
    s.g = (0.34 + 0.66 * smooth(t / 0.30)) * (1.0 - 0.72 * edge);
    s.g *= 0.95 + 0.10 * hash(i as i64, k as i64, 3);
    s.g *= 0.72 + 0.28 * smooth(d / 0.012);
    s.wood(x, y, 23)
}

/// Two panels in a frame; `heart`: cut out of the upper one.
fn panelled(x: f64, y: f64, heart: bool) -> Spot {
    const STILE: f64 = 0.066;
    let fields = [
        [STILE, 0.075, 0.5 - STILE, 0.56],
        [STILE, 0.645, 0.5 - STILE, 1.15],
    ];
    let Some((k, d)) = opening(&fields, x, y) else {
        return frame(x, y, STILE, 0.5, 31);
    };
    if heart && k == 0 {
        // (a² + b² − 1)³ = a² b³, 11 cm wide.
        let (a, b) = ((x - 0.25) / 0.048, (0.31 - y) / 0.048);
        let f = (a * a + b * b - 1.0).powi(3) - a * a * b.powi(3);
        if f < 0.0 {
            return Spot {
                h: -0.022,
                g: 0.07,
                rough: 0.7,
                bare: false,
            };
        }
    }
    panel(d).wood(y, x, 33 + k as u64)
}

fn boarded_shutter(x: f64, y: f64) -> Spot {
    for (at, k) in [(0.20, 0), (1.05, 1)] {
        let d = 0.048 - (y - at).abs();
        if d > 0.0 {
            let h = 0.018 * smooth(d / 0.006);
            if let Some(s) = strap(x, y, at, 0.36, 0.018) {
                return s;
            }
            return Spot { h, ..PLAIN }.wood(x, y, 41 + k);
        }
    }
    boards(x, y, 0.125, 43)
}

// --- Doors: a leaf of 1.0 × 2.15 m ------------------------------------------

const DOOR_M: (f64, f64) = (1.0, 2.15);

fn panelled_door(x: f64, y: f64) -> Spot {
    const STILE: f64 = 0.115;
    const ROWS: [(f64, f64); 3] = [(0.115, 0.480), (0.570, 1.020), (1.190, 1.940)];
    let mut fields = [[0.0; 4]; 6];
    for (i, (top, bottom)) in ROWS.into_iter().enumerate() {
        fields[2 * i] = [STILE, top, 0.455, bottom];
        fields[2 * i + 1] = [0.545, top, 1.0 - STILE, bottom];
    }
    if let Some(s) = lever(x, y, (0.945, 1.09)) {
        return s;
    }
    // The letter box.
    let slot = inside([0.37, 1.085, 0.63, 1.130], x, y);
    if slot > 0.0 {
        return Spot::steel(0.004 * smooth(slot / 0.006));
    }
    match opening(&fields, x, y) {
        Some((0 | 1, d)) => Spot::glass(d),
        Some((k, d)) => panel(d).wood(y, x, 53 + k as u64),
        None => frame(x, y, STILE, 1.0, 51),
    }
}

fn modern_door(x: f64, y: f64) -> Spot {
    // A long bar on two feet.
    let bar = 1.0 - ((x - 0.915) / 0.014).powi(2);
    if bar > 0.0 && (0.60..1.60).contains(&y) {
        return Spot::steel(0.040 + 0.012 * bar.sqrt());
    }
    let pane = inside([0.640, 0.250, 0.800, 1.900], x, y);
    if pane > 0.0 {
        return Spot::glass(pane);
    }
    let mut s = PLAIN;
    s.rough = 0.55;
    if x < 0.615 {
        let t = (y - 0.25) / 0.33;
        let to_groove = (t - t.round()).abs() * 0.33;
        if to_groove < 0.006 && t > -0.5 && t < 5.5 {
            s.h = -0.005 * (1.0 - smooth(to_groove / 0.006));
            s.g = 0.55;
        }
    }
    s.g *= 1.0 + 0.03 * grain(y, x, 61);
    s
}

fn boarded_door(x: f64, y: f64) -> Spot {
    for at in [0.33, 1.78] {
        if let Some(s) = strap(x, y, at, 0.74, 0.0) {
            return s;
        }
    }
    ring(x, y, (0.90, 1.08)).unwrap_or_else(|| boards(x, y, 1.0 / 6.0, 71))
}

fn heavy_door(x: f64, y: f64) -> Spot {
    const STILE: f64 = 0.125;
    if let Some(s) = ring(x, y, (0.935, 1.08)) {
        return s;
    }
    let field = [STILE, 0.14, 1.0 - STILE, 1.99];
    let d = inside(field, x, y);
    if d <= 0.0 {
        return frame(x, y, STILE, 1.0, 81);
    }
    // Rows of studs on the boards.
    let (col, row) = ((x - 0.1875) / 0.125, (y - 0.30) / 0.306);
    let (dx, dy) = ((col - col.round()) * 0.125, (row - row.round()) * 0.306);
    let r = (dx * dx + dy * dy).sqrt() / 0.013;
    let base = -0.010 * smooth(d / 0.004);
    if r < 1.0 && (0.0..=5.0).contains(&row.round()) && (0.0..=5.0).contains(&col.round()) {
        return PLAIN.iron(base + 0.011 * (1.0 - r * r).sqrt());
    }
    let mut s = boards(x - STILE, y, 0.1875, 83);
    s.h += base;
    s
}

fn tall_door(x: f64, y: f64) -> Spot {
    // Two narrow leaves, the right one's edge over the left one's.
    let lap = (x - 0.5).abs();
    if lap < 0.022 {
        let mut s = PLAIN.wood(y, x, 91);
        s.h = 0.012 * smooth((0.022 - lap) / 0.006);
        return s;
    }
    let knob = ((x - 0.575).powi(2) + (y - 1.10).powi(2)).sqrt() / 0.026;
    if knob < 1.0 {
        return Spot::steel(0.030 * (1.0 - knob * knob).sqrt());
    }
    let left = if x < 0.5 { x } else { 1.0 - x };
    let fields = [
        [0.080, 0.095, 0.405, 0.420],
        [0.080, 0.505, 0.405, 1.350],
        [0.080, 1.440, 0.405, 1.990],
    ];
    match opening(&fields, left, y) {
        Some((k, d)) => {
            // A second moulding inside the panel.
            let mut s = panel(d);
            s.h += 0.005 * (smooth((d - 0.060) / 0.008) - smooth((d - 0.076) / 0.008));
            s.wood(y, x, 93 + k as u64)
        }
        None => frame(left, y, 0.080, 0.485, 91),
    }
}

/// A place of piece `cell` of `sheet`, `u, v` from the hinge and the top.
fn spot(sheet: &str, cell: usize, u: f64, v: f64) -> Option<Spot> {
    let (w, h) = size_m(sheet);
    let (x, y) = (u * w, v * h);
    let mut s = match (sheet, *cells(sheet).get(cell)?) {
        ("shutters", "louvred") => louvred(x, y),
        ("shutters", "panelled") => panelled(x, y, false),
        ("shutters", "boarded") => boarded_shutter(x, y),
        ("shutters", "heart") => panelled(x, y, true),
        ("doors", "panelled") => panelled_door(x, y),
        ("doors", "modern") => modern_door(x, y),
        ("doors", "boarded") => boarded_door(x, y),
        ("doors", "heavy") => heavy_door(x, y),
        ("doors", "tall") => tall_door(x, y),
        _ => return None,
    };
    // The leaf's own edge: rounded, and the gap round it.
    let d = inside([0.0, 0.0, w, h], x, y);
    let round = smooth(d / 0.006);
    s.h -= 0.005 * (1.0 - round);
    if !s.bare {
        s.g *= 0.45 + 0.55 * round;
    }
    Some(s)
}

fn size_m(sheet: &str) -> (f64, f64) {
    if sheet == "doors" { DOOR_M } else { SHUTTER_M }
}

/// The mean over a box of `r` texels to each side, along one direction.
fn blurred(v: &[f64], w: usize, h: usize, r: usize, down: bool) -> Vec<f64> {
    let (lines, n) = if down { (w, h) } else { (h, w) };
    let at = |line: usize, i: usize| if down { i * w + line } else { line * w + i };
    let mut out = vec![0.0; v.len()];
    let mut sums = vec![0.0; n + 1];
    for line in 0..lines {
        for i in 0..n {
            sums[i + 1] = sums[i] + v[at(line, i)];
        }
        for i in 0..n {
            let (a, b) = (i.saturating_sub(r), (i + r + 1).min(n));
            out[at(line, i)] = (sums[b] - sums[a]) / (b - a) as f64;
        }
    }
    out
}

/// How much of a texel is paint, by its roughness (the shader's rule).
fn painted(rough: f64) -> f64 {
    let (a, b) = (f64::from(BARE[0]), f64::from(BARE[1]));
    ((rough - a) / (b - a)).clamp(0.0, 1.0)
}

/// A drawn cell: colour with roughness, and unit normals; [`CELL_W`] ×
/// [`CELL_H`] with its border.
struct Drawn {
    texels: Vec<[f32; 7]>,
    bare: f64,
}

fn draw(sheet: &str, cell: usize) -> Option<Drawn> {
    let g = (f64::from(GUTTER) * DRAWN_PX as f64).round() as usize;
    let (w, h) = (CELL_W - 2 * g, CELL_H - 2 * g);
    let (wm, hm) = size_m(sheet);
    let mut spots = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = ((x as f64 + 0.5) / w as f64, (y as f64 + 0.5) / h as f64);
            spots.push(spot(sheet, cell, u, v)?);
        }
    }
    let height: Vec<f64> = spots.iter().map(|s| s.h).collect();
    // The shade in corners: how far a place lies below what is round it.
    let (rx, ry) = (0.012 / wm * w as f64, 0.012 / hm * h as f64);
    let round = blurred(&height, w, h, rx as usize, false);
    let round = blurred(&round, w, h, ry as usize, true);
    let (dx, dy) = (wm / w as f64, hm / h as f64);
    let mut light = Vec::with_capacity(w * h);
    let (mut paint, mut bare) = (0.0, 0.0);
    for (s, r) in spots.iter().zip(&round) {
        let below = r - s.h;
        let shade = (1.0 - 55.0 * below.max(0.0)).max(0.4) + (9.0 * -below.min(0.0)).min(0.08);
        let rough = if s.bare {
            s.rough
        } else {
            s.rough.clamp(f64::from(BARE[1]), 0.9)
        };
        let g = if s.bare { s.g } else { s.g * shade };
        let p = painted(rough);
        paint += p * g;
        bare += (1.0 - p) * g;
        light.push((g, rough, p));
    }
    let n = (w * h) as f64;
    let scale = f64::from(NEUTRAL) / (paint / n);
    let mut texels = Vec::with_capacity(CELL_W * CELL_H);
    for y in 0..CELL_H {
        for x in 0..CELL_W {
            let place = |v: usize, n: usize| v.saturating_sub(g).min(n - 1);
            let (i, j) = (place(x, w), place(y, h));
            let at = |i: usize, j: usize| height[j * w + i];
            let (il, ir) = (i.saturating_sub(1), (i + 1).min(w - 1));
            let (jt, jb) = (j.saturating_sub(1), (j + 1).min(h - 1));
            let slope = |d: f64| d.clamp(-STEEPEST, STEEPEST);
            let nx = slope(-(at(ir, j) - at(il, j)) / ((ir - il) as f64 * dx));
            // Up the picture is up the leaf.
            let ny = slope((at(i, jb) - at(i, jt)) / ((jb - jt) as f64 * dy));
            let len = (nx * nx + ny * ny + 1.0).sqrt();
            let (g, rough, p) = light[j * w + i];
            let c = if p > 0.5 { (g * scale).min(1.0) } else { g } as f32;
            texels.push([
                c,
                c,
                c,
                rough as f32,
                (nx / len) as f32,
                (ny / len) as f32,
                (1.0 / len) as f32,
            ]);
        }
    }
    Some(Drawn {
        texels,
        bare: bare / n,
    })
}

/// A sheet as it is drawn.
pub struct Sheet {
    cells: Vec<Option<Drawn>>,
}

impl Sheet {
    /// `None`: no sheet of that id.
    pub fn draw(id: &str) -> Option<Self> {
        SHEET_IDS.contains(&id).then(|| Self {
            cells: (0..CELLS).map(|c| draw(id, c)).collect(),
        })
    }

    /// What the bare places add to the mean colour of `cell`.
    pub fn bare(&self, cell: usize) -> f32 {
        self.cells[cell].as_ref().map_or(0.0, |d| d.bare as f32)
    }

    /// Colour (linear) with roughness, and unit normals, `px` wide and high.
    pub fn maps(&self, px: u32) -> Result<(Plane, Plane), String> {
        let px = px as usize;
        if px == 0 || !DRAWN_PX.is_multiple_of(px) || !px.is_multiple_of(COLUMNS * ROWS) {
            return Err(format!("no sheet of {px} px"));
        }
        let k = DRAWN_PX / px;
        let (cw, ch) = (px / COLUMNS, px / ROWS);
        let mut colour = Plane::new(px as u32, px as u32, 4);
        let mut normal = Plane::new(px as u32, px as u32, 3);
        let empty = [NEUTRAL, NEUTRAL, NEUTRAL, 0.5, 0.0, 0.0, 1.0];
        for y in 0..px {
            for x in 0..px {
                let cell = y / ch * COLUMNS + x / cw;
                let mut t = [0.0f32; 7];
                match &self.cells[cell] {
                    Some(d) => {
                        for j in 0..k {
                            for i in 0..k {
                                let at = (y % ch * k + j) * CELL_W + x % cw * k + i;
                                (0..7).for_each(|c| t[c] += d.texels[at][c]);
                            }
                        }
                        t.iter_mut().for_each(|v| *v /= (k * k) as f32);
                    }
                    None => t = empty,
                }
                let i = y * px + x;
                colour.data[i * 4..i * 4 + 4].copy_from_slice(&t[..4]);
                let len = (t[4] * t[4] + t[5] * t[5] + t[6] * t[6]).sqrt().max(1e-6);
                (0..3).for_each(|c| normal.data[i * 3 + c] = t[4 + c] / len);
            }
        }
        Ok((colour, normal))
    }
}

/// The sheets for review: every piece in `colour` (sRGB, one per sheet)
/// under a sun from the upper left, two metres of wall to 1,000 px.
pub fn review(id: &str, tones: &[[f32; 3]]) -> Option<image::RgbImage> {
    use crate::convert::{to_linear, to_srgb};
    let sheet = Sheet::draw(id)?;
    let (colour, normal) = sheet.maps(1024).ok()?;
    let names = cells(id);
    let (wm, hm) = size_m(id);
    let per_m = 420.0;
    let (w, h) = ((wm * per_m) as u32, (hm * per_m) as u32);
    let gap = 24;
    let mut out = image::RgbImage::from_pixel(
        gap + (w + gap) * names.len() as u32,
        gap + (h + gap) * tones.len() as u32,
        image::Rgb([214, 208, 196]),
    );
    let l = (0.55f32 * 0.55 + 0.5 * 0.5 + 0.67 * 0.67).sqrt();
    let sun = [-0.55 / l, 0.5 / l, 0.67 / l];
    for (row, tone) in tones.iter().enumerate() {
        let tone = tone.map(to_linear);
        for cell in 0..names.len() {
            let [x0, y0, pw, ph] = super::picture(cell);
            let bare = if id == "doors" { sheet.bare(cell) } else { 0.0 };
            for y in 0..h {
                for x in 0..w {
                    let u = x0 + pw * (x as f32 + 0.5) / w as f32;
                    let v = y0 + ph * (y as f32 + 0.5) / h as f32;
                    let (i, j) = ((u * 1024.0) as u32, (v * 1024.0) as u32);
                    let t = std::array::from_fn(|c| colour.at(i, j, c));
                    let n: [f32; 3] = std::array::from_fn(|c| normal.at(i, j, c));
                    let d = (n[0] * sun[0] + n[1] * sun[1] + n[2] * sun[2]).max(0.0);
                    let c = super::colour_of(t, tone, bare)
                        .map(|c| (to_srgb(c * (0.35 + 1.0 * d)) * 255.0).round() as u8);
                    out.put_pixel(
                        gap + cell as u32 * (w + gap) + x,
                        gap + row as u32 * (h + gap) + y,
                        image::Rgb(c),
                    );
                }
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::joinery::{DOOR_BARE, colour_of, picture};
    use crate::web_set::Family;

    /// The mean colour of the picture of `cell` at a level.
    fn mean(p: &Plane, cell: usize, tone: [f32; 3], bare: f32) -> [f32; 3] {
        let [x, y, w, h] = picture(cell).map(|v| (v * p.width as f32).round() as u32);
        let mut s = [0.0f64; 3];
        for j in y..y + h {
            for i in x..x + w {
                let c = colour_of(std::array::from_fn(|c| p.at(i, j, c)), tone, bare);
                (0..3).for_each(|k| s[k] += f64::from(c[k]));
            }
        }
        s.map(|v| (v / f64::from(w * h)) as f32)
    }

    /// Every colour a leaf has in `assets/building-styles.toml` (linear).
    fn tones() -> Vec<[f32; 3]> {
        let text = include_str!("../../../../assets/building-styles.toml");
        let hex = |s: &str| {
            let v = u32::from_str_radix(s.trim_matches(['"', '#']), 16).ok()?;
            Some([v >> 16, v >> 8, v].map(|c| crate::convert::to_linear((c & 255) as f32 / 255.0)))
        };
        text.lines()
            .filter(|l| l.starts_with("door = ") || l.starts_with("shutters = \"#"))
            .filter_map(|l| hex(l.split(" = ").nth(1)?))
            .collect()
    }

    /// The rule of the plan: with its picture a shutter or door has the
    /// colour of its style on average, within 3 %, in the full size and as
    /// small as the shader still draws it.
    #[test]
    fn a_leaf_has_its_styles_colour_on_average() {
        let tones = tones();
        assert!(tones.len() >= 12, "{}", tones.len());
        for id in SHEET_IDS {
            let sheet = Sheet::draw(id).unwrap();
            let bare = |c: usize| if id == "doors" { DOOR_BARE[c] } else { 0.0 };
            for c in 0..cells(id).len() {
                let made = sheet.bare(c);
                assert!((made - bare(c)).abs() < 0.0008, "{id} {c}: bare {made:.4}");
            }
            let mut level = sheet.maps(1024).unwrap().0;
            while level.width >= 128 {
                for c in 0..cells(id).len() {
                    for tone in &tones {
                        let m = mean(&level, c, *tone, bare(c));
                        for k in 0..3 {
                            // 3 %, or half a step of an 8-bit picture.
                            let off = (m[k] - tone[k]).abs();
                            let most = (0.03 * tone[k]).max(0.0015);
                            assert!(off < most, "{id} {c} {}: {m:?} {tone:?}", level.width);
                        }
                    }
                }
                level = level.half();
            }
        }
    }

    /// Slats, panels and boards end inside the leaf: the outermost texels
    /// of a picture are its frame, and the border repeats them.
    #[test]
    fn nothing_is_cut_off_at_the_leafs_edge() {
        for id in SHEET_IDS {
            let sheet = Sheet::draw(id).unwrap();
            let (p, _) = sheet.maps(1024).unwrap();
            for c in 0..cells(id).len() {
                let [x, y, w, h] = picture(c).map(|v| (v * 1024.0).round() as u32);
                for j in 0..h {
                    assert_eq!(p.at(x - 8, y + j, 0), p.at(x - 1, y + j, 0));
                    assert_eq!(p.at(x + w, y + j, 0), p.at(x + w + 7, y + j, 0));
                }
                for i in 0..w {
                    assert_eq!(p.at(x + i, y - 8, 0), p.at(x + i, y - 1, 0));
                }
            }
        }
        // The louvres: whole slats between the rails.
        let dark = |v: f64| spot("shutters", 0, 0.5, v).unwrap().g < 0.6;
        let steps = (0..2000).map(|i| dark(f64::from(i) / 2000.0));
        let all: Vec<bool> = steps.collect();
        let slats = all.windows(2).filter(|w| !w[0] && w[1]).count();
        assert!((20..26).contains(&slats), "{slats}");
    }

    /// Glass and steel are told from paint in every format.
    #[test]
    fn glass_is_told_from_paint_after_compression() {
        let sheet = Sheet::draw("doors").unwrap();
        let (p, _) = sheet.maps(256).unwrap();
        for f in Family::ALL {
            let t = crate::convert::encode_albedo(&p, "doors", f).unwrap();
            let rgba = crate::convert::decode_level(&t, 0);
            let mut wrong = 0;
            for (i, px) in rgba.chunks(4).enumerate() {
                let want = painted(f64::from(p.data[i * 4 + 3]));
                let got = painted(f64::from(px[3]) / 255.0);
                wrong += usize::from((want - got).abs() > 0.5);
            }
            assert!(wrong < 256 * 256 / 200, "{}: {wrong}", f.name());
        }
    }

    #[test]
    fn the_sheets_have_every_size_of_the_library() {
        let sheet = Sheet::draw("shutters").unwrap();
        for px in Family::ALL.iter().flat_map(|f| f.sizes()).chain([1024]) {
            let (c, n) = sheet.maps(px).unwrap();
            assert_eq!((c.width, n.height), (px, px));
        }
        assert!(sheet.maps(1000).is_err());
        assert!(Sheet::draw("roof_slate").is_none());
    }
}
