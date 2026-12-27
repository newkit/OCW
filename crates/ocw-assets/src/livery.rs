//! The "newk it" bike and livery (spec 14 Phase 15, *The "newk it" bike*;
//! Phase 4, 4B): the user's own road bike, modelled from their photos.
//! The name "newk it" and the livery are the user's design and are used
//! with their permission; no other maker's name or logo is drawn (the
//! components, tyres, rims and computer are generic shapes).
//!
//! The livery is geometry in its own paint slots, no textures (WebGL 2 and
//! phones: no texture memory, sharp at any distance): "newk it" in hot
//! pink italic Gobold Uplow letters, a light outline, along both sides of the
//! down tube, a unicorn head on the head tube's front (white, closed eye,
//! rainbow mane, golden horn – our own drawing in the style of the user's
//! sticker), the rims' letters (pink at the front with a pink panel,
//! yellow at the rear) and the fork's pink inner faces. The frame's paint –
//! black with holographic slivers fading into a pink → burgundy → green
//! colour-shift pearl – is the renderer's `flake`
//! material (`ocw-render::gear`).
//!
//! Decals lie on the drawn surface: every decal triangle is cut at the
//! edges of the tube's mesh and laid flat on its facets, a hair above them,
//! with the surface's own normals; a rim face is a plane.

use crate::stable::Stable;
use std::f32::consts::{PI, TAU};

use glam::{Vec2, Vec3};

use crate::bikes::surface::{Net, Tube};
use crate::mesh::{Parts, Shape};

/// The bike's name in the garage (the user's brand, used with permission).
pub const NAME: &str = "newk it";
/// The frameset variant: the aero frame's shape tuned to the photos and
/// the bike's stock build, with the livery.
pub const FRAME_VARIANT: &str = "frame-aero-newkit";
/// The livery alone, a free paint for the other road frames.
pub const PAINT_VARIANT: &str = "paint-newkit";
/// Not a catalogue variant: the "newk it" frame painted another colour
/// (the livery off, the rest of its build kept).
pub const PAINT_PLAIN: &str = "paint-plain";
/// The file of the "newk it" bike.
pub const FILE: &str = "bikes/bike-road-aero-newkit.glb";

/// The livery's slots.
pub const FLAKE: &str = "flake";
pub const PINK: &str = "livery_pink";
pub const LIGHT: &str = "livery_light";
pub const YELLOW: &str = "livery_yellow";
pub const BLUE: &str = "livery_blue";
pub const GREEN: &str = "livery_green";
pub const WHITE: &str = "livery_white";
pub const INK: &str = "livery_ink";
pub const ANODISED: &str = "anodised_green";
pub const TAPE_PINK: &str = "bar_tape_pink";
pub const BOTTLE_BLACK: &str = "bottle_black";
/// The "newk it" wheels' black spokes.
pub const SPOKE_BLACK: &str = "spoke_black";

/// The variants a bike is drawn with for frame colour `frame` (the look's
/// frame colour, `None`: unknown): the livery when the colour is
/// [`ocw_core::bike::NEWKIT_LIVERY`] (spec 14 Phase 4, 4B: a free paint
/// that travels as the frame colour, like bare carbon), the "newk it"
/// frame without its livery when it is painted another colour.
pub fn with_paint(mut variants: Vec<String>, frame: Option<ocw_core::Rgb>) -> Vec<String> {
    let Some(frame) = frame else {
        return variants;
    };
    if frame == ocw_core::bike::NEWKIT_LIVERY {
        if !variants.iter().any(|v| v == PAINT_VARIANT) {
            variants.push(PAINT_VARIANT.into());
        }
    } else if variants.iter().any(|v| v == FRAME_VARIANT) {
        variants.push(PAINT_PLAIN.into());
    }
    variants
}

/// The paint a new bike gets with a frameset of model `model`: the
/// "newk it" frame comes in its livery.
pub fn default_paint(model: &str) -> Option<ocw_core::Rgb> {
    (model == FRAME_VARIANT).then_some(ocw_core::bike::NEWKIT_LIVERY)
}

// --- The lettering -----------------------------------------------------------

/// "newk it" in Gobold Uplow, traced once from the licensed font into
/// polygons (spec 3.2.7 *Exception – lettering as geometry*; the font
/// file itself is never in the repository).
mod newkit_lettering;

/// The lettering's ink height (lowest point to the top of the k) in
/// units of a caller's `size`, and how far the ink's middle sits above
/// v = 0 – the box of the hand-drawn block letters it replaced, so the
/// letters keep their size and place on the tube and the rims.
const LETTER_HEIGHT: f32 = 1.75;
const LETTER_RAISE: f32 = 0.105;

/// The letters of "newk it" as closed contours in x-heights (baseline 0,
/// the ink's left edge at 0), each letter's contours in turn.
pub fn contours() -> Vec<Vec<Vec2>> {
    newkit_lettering::LETTERS
        .iter()
        .flat_map(|(_, cs)| cs.iter())
        .map(|c| c.iter().map(|&(x, y)| Vec2::new(x, y)).collect())
        .collect()
}

/// Is `p` inside the contours (non-zero winding)?
fn inside(contours: &[Vec<Vec2>], p: Vec2) -> bool {
    let mut w = 0i32;
    for c in contours {
        for i in 0..c.len() {
            let (a, b) = (c[i], c[(i + 1) % c.len()]);
            if (a.y <= p.y) != (b.y <= p.y) {
                let x = a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y);
                if x > p.x {
                    w += if b.y > a.y { 1 } else { -1 };
                }
            }
        }
    }
    w != 0
}

/// The area inside `contours` as triangles (a constrained Delaunay
/// triangulation of the contours' points, the triangles inside kept).
fn fill_contours(contours: &[Vec<Vec2>]) -> Flat {
    fill_leaning(contours, 0.0)
}

/// [`fill_contours`] with the points leaning by `lean` while the triangles
/// are chosen. In a regular outline – a ring, a toothed wheel, a rectangle
/// – four corners lie on one circle, and the last bit of a sine (which
/// differs between the platforms) would choose the diagonal; leaning,
/// they do not.
pub(crate) fn fill_leaning(contours: &[Vec<Vec2>], lean: f64) -> Flat {
    use spade::{ConstrainedDelaunayTriangulation, Point2, Triangulation};
    let mut cdt = ConstrainedDelaunayTriangulation::<Point2<f64>>::new();
    let mut own: Vec<Vec2> = Vec::new();
    for c in contours {
        let handles: Vec<_> = c
            .iter()
            .map(|p| {
                let (x, y) = (f64::from(p.x), f64::from(p.y));
                let v = cdt
                    .insert(Point2::new(x + lean * y, y))
                    .expect("a finite point");
                if v.index() >= own.len() {
                    own.resize(v.index() + 1, *p);
                }
                own[v.index()] = *p;
                v
            })
            .collect();
        for i in 0..handles.len() {
            let (a, b) = (handles[i], handles[(i + 1) % handles.len()]);
            if a != b && cdt.can_add_constraint(a, b) {
                cdt.add_constraint(a, b);
            }
        }
    }
    let mut flat = Flat::default();
    for face in cdt.inner_faces() {
        let tri = face.vertices().map(|v| own[v.fix().index()]);
        if inside(contours, (tri[0] + tri[1] + tri[2]) / 3.0) {
            flat.add_ccw(&tri);
        }
    }
    flat
}

/// How a stroke ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ends {
    /// A round cap (the down tube's rounded letters).
    Round,
    /// Square, the stroke extended by half its width (the rims' blocks).
    Square,
}

/// Flat triangles in decal coordinates (metres on the surface; CCW).
#[derive(Debug, Clone, Default)]
pub struct Flat {
    pub pts: Vec<Vec2>,
    pub tris: Vec<[u32; 3]>,
}

impl Flat {
    fn add(&mut self, pts: &[Vec2], tris: &[[u32; 3]]) {
        let base = self.pts.len() as u32;
        self.pts.extend_from_slice(pts);
        self.tris.extend(tris.iter().map(|t| t.map(|i| base + i)));
    }

    /// One triangle, turned counter-clockwise.
    fn add_ccw(&mut self, t: &[Vec2; 3]) {
        if (t[1] - t[0]).perp_dot(t[2] - t[0]) < 0.0 {
            self.add(&[t[0], t[2], t[1]], &[[0, 1, 2]]);
        } else {
            self.add(t, &[[0, 1, 2]]);
        }
    }

    /// A band `2 hw` wide centred on the closed `contour` (mitred
    /// corners): drawn under a fill of the contour it shows as a border
    /// `hw` wide round it.
    pub fn ring(&mut self, contour: &[Vec2], hw: f32) {
        let n = contour.len();
        if n < 3 {
            return;
        }
        let dir = |i: usize| (contour[(i + 1) % n] - contour[i]).normalize_or_zero();
        let offset: Vec<Vec2> = (0..n)
            .map(|i| {
                let (a, b) = (dir((i + n - 1) % n).perp(), dir(i).perp());
                let m = (a + b).normalize_or(a);
                m * (hw / m.dot(a).max(0.35))
            })
            .collect();
        for i in 0..n {
            let j = (i + 1) % n;
            let (l0, r0) = (contour[i] + offset[i], contour[i] - offset[i]);
            let (l1, r1) = (contour[j] + offset[j], contour[j] - offset[j]);
            for t in [[l0, r0, l1], [r0, r1, l1]] {
                if (t[1] - t[0]).perp_dot(t[2] - t[0]).abs() > 1e-14 {
                    self.add_ccw(&t);
                }
            }
        }
    }

    pub fn triangles(&self) -> usize {
        self.tris.len()
    }

    /// A filled disc (`sides` triangles).
    pub fn disc(&mut self, c: Vec2, r: f32, sides: u32) {
        self.ellipse(c, Vec2::new(r, r), 0.0, sides);
    }

    /// A filled ellipse with half-axes `r`, turned by `rot` (radians).
    pub fn ellipse(&mut self, c: Vec2, r: Vec2, rot: f32, sides: u32) {
        let (s, co) = rot.sin_cos();
        let mut pts = vec![c];
        for k in 0..sides {
            let t = k as f32 / sides as f32 * TAU;
            let p = Vec2::new(r.x * t.cos(), r.y * t.sin());
            pts.push(c + Vec2::new(p.x * co - p.y * s, p.x * s + p.y * co));
        }
        let tris: Vec<[u32; 3]> = (0..sides)
            .map(|k| [0, 1 + k, 1 + (k + 1) % sides])
            .collect();
        self.add(&pts, &tris);
    }

    /// A filled convex polygon (any winding).
    pub fn polygon(&mut self, pts: &[Vec2]) {
        let area: f32 = (0..pts.len())
            .map(|i| pts[i].perp_dot(pts[(i + 1) % pts.len()]))
            .sum();
        let pts: Vec<Vec2> = if area < 0.0 {
            pts.iter().rev().copied().collect()
        } else {
            pts.to_vec()
        };
        let tris: Vec<[u32; 3]> = (1..pts.len() as u32 - 1).map(|k| [0, k, k + 1]).collect();
        self.add(&pts, &tris);
    }

    /// A stroke `2 hw` wide along `path` (mitred corners), cut into
    /// pieces at most `step` long (curved surfaces).
    pub fn stroke(&mut self, path: &[Vec2], hw: f32, ends: Ends, step: f32) {
        let mut path: Vec<Vec2> = path.to_vec();
        path.dedup_by(|a, b| a.distance(*b) < 1e-7);
        if path.len() < 2 {
            if let Some(&p) = path.first() {
                self.disc(p, hw, 8);
            }
            return;
        }
        let n = path.len();
        if ends == Ends::Square {
            let d0 = (path[1] - path[0]).normalize();
            let d1 = (path[n - 1] - path[n - 2]).normalize();
            path[0] -= d0 * hw;
            path[n - 1] += d1 * hw;
        }
        let dir = |i: usize| (path[i + 1] - path[i]).normalize();
        let offset = |i: usize| -> Vec2 {
            if i == 0 {
                return dir(0).perp() * hw;
            }
            if i == n - 1 {
                return dir(n - 2).perp() * hw;
            }
            let (a, b) = (dir(i - 1).perp(), dir(i).perp());
            let m = (a + b).normalize_or(a);
            m * (hw / m.dot(a).max(0.35))
        };
        for i in 0..n - 1 {
            let (a, b) = (path[i], path[i + 1]);
            let (oa, ob) = (offset(i), offset(i + 1));
            let k = ((a.distance(b) / step).ceil() as u32).max(1);
            let mut pts = Vec::with_capacity(2 * (k as usize + 1));
            for j in 0..=k {
                let t = j as f32 / k as f32;
                let c = a.lerp(b, t);
                let o = oa.lerp(ob, t);
                pts.push(c + o);
                pts.push(c - o);
            }
            let tris: Vec<[u32; 3]> = (0..k)
                .flat_map(|j| {
                    let (l0, r0, l1, r1) = (2 * j, 2 * j + 1, 2 * j + 2, 2 * j + 3);
                    [[l0, r0, l1], [r0, r1, l1]]
                })
                .collect();
            self.add(&pts, &tris);
        }
        if ends == Ends::Round {
            self.disc(path[0], hw, 8);
            self.disc(path[n - 1], hw, 8);
        }
    }

    /// The triangles cut at the line `p[axis] = at`: none crosses it.
    pub fn split(&mut self, axis: usize, at: f32) {
        let mut out = Flat::default();
        for t in &self.tris {
            let tri = t.map(|i| self.pts[i as usize]);
            let side = |p: Vec2| p[axis] - at;
            let s = tri.map(side);
            if s.iter().all(|v| *v >= -1e-7) || s.iter().all(|v| *v <= 1e-7) {
                out.add(&tri, &[[0, 1, 2]]);
                continue;
            }
            for keep in [1.0f32, -1.0] {
                let mut poly: Vec<Vec2> = Vec::with_capacity(4);
                for i in 0..3 {
                    let (p, q) = (tri[i], tri[(i + 1) % 3]);
                    let (sp, sq) = (s[i] * keep, s[(i + 1) % 3] * keep);
                    if sp >= 0.0 {
                        poly.push(p);
                    }
                    if (sp > 0.0 && sq < 0.0) || (sp < 0.0 && sq > 0.0) {
                        poly.push(p.lerp(q, sp / (sp - sq)));
                    }
                }
                for k in 1..poly.len().saturating_sub(1) {
                    let (a, b, c) = (poly[0], poly[k], poly[k + 1]);
                    if (b - a).perp_dot(c - a).abs() > 1e-12 {
                        out.add(&[a, b, c], &[[0, 1, 2]]);
                    }
                }
            }
        }
        *self = out;
    }

    /// Moved by `d` and scaled by `s` about the origin.
    pub fn transformed(&self, s: f32, d: Vec2) -> Flat {
        Flat {
            pts: self.pts.iter().map(|p| *p * s + d).collect(),
            tris: self.tris.clone(),
        }
    }
}

/// The outline in table units: a gap of background, then a white line.
const OUTLINE_GAP: f32 = 0.045;
const OUTLINE_LINE: f32 = 0.035;
/// How much taller than the ink the outline's far edge makes the word
/// (table units, both sides) - for sizing a word to a surface.
pub const OUTLINE_EXTRA: f32 = 2.0 * (OUTLINE_GAP + OUTLINE_LINE);
/// The word with its outline is this many times `LETTER_HEIGHT` × `size`
/// high.
fn silhouette() -> f32 {
    let (lo, hi) = newkit_lettering::LETTERS
        .iter()
        .flat_map(|(_, cs)| cs.iter())
        .flat_map(|c| c.iter())
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(l, h), p| {
            (l.min(p.1), h.max(p.1))
        });
    1.0 + OUTLINE_EXTRA / (hi - lo)
}

/// `contour` with the points that lie within `tol` of the line between
/// their neighbours' kept points dropped (Douglas-Peucker on a closed
/// outline: split at the point farthest from the first).
fn simplified(contour: &[Vec2], tol: f32) -> Vec<Vec2> {
    fn walk(pts: &[Vec2], tol: f32, out: &mut Vec<Vec2>) {
        let (a, b) = (pts[0], pts[pts.len() - 1]);
        let ab = b - a;
        let dist = |p: Vec2| {
            if ab.length_squared() < 1e-12 {
                p.distance(a)
            } else {
                ab.perp_dot(p - a).abs() / ab.length()
            }
        };
        let (mut at, mut far) = (0, 0.0f32);
        for (i, p) in pts.iter().enumerate().take(pts.len() - 1).skip(1) {
            if dist(*p) > far {
                (at, far) = (i, dist(*p));
            }
        }
        if far > tol {
            walk(&pts[..=at], tol, out);
            out.pop();
            walk(&pts[at..], tol, out);
        } else {
            out.push(a);
            out.push(b);
        }
    }
    let n = contour.len();
    if n < 4 {
        return contour.to_vec();
    }
    let half = (0..n)
        .max_by(|&i, &j| {
            contour[i]
                .distance(contour[0])
                .total_cmp(&contour[j].distance(contour[0]))
        })
        .unwrap_or(n / 2);
    let mut first: Vec<Vec2> = Vec::new();
    walk(&contour[..=half], tol, &mut first);
    let mut second: Vec<Vec2> = Vec::new();
    let tail: Vec<Vec2> = contour[half..]
        .iter()
        .chain(&contour[..1])
        .copied()
        .collect();
    walk(&tail, tol, &mut second);
    first.pop();
    second.pop();
    first.extend(second);
    first
}

/// A closed `contour`'s ring from `d` to `d + w` outside it, round at
/// the corners.
fn outer_ring(flat: &mut Flat, contour: &[Vec2], d: f32, w: f32) {
    let n = contour.len();
    let area: f32 = (0..n)
        .map(|i| contour[i].perp_dot(contour[(i + 1) % n]))
        .sum();
    // Outward normal of an edge: to the left for clockwise (area < 0).
    let out = |a: Vec2, b: Vec2| {
        let e = (b - a).normalize_or_zero();
        if area < 0.0 {
            Vec2::new(-e.y, e.x)
        } else {
            Vec2::new(e.y, -e.x)
        }
    };
    for i in 0..n {
        let (p, q) = (contour[i], contour[(i + 1) % n]);
        let nm = out(p, q);
        for t in [
            [p + nm * d, p + nm * (d + w), q + nm * d],
            [p + nm * (d + w), q + nm * (d + w), q + nm * d],
        ] {
            if (t[1] - t[0]).perp_dot(t[2] - t[0]).abs() > 1e-14 {
                flat.add_ccw(&t);
            }
        }
        // The corner at q: an arc between this edge's normal and the next's
        // (only where the outline opens up, i.e. a convex corner).
        let r = contour[(i + 2) % n];
        let nn = out(q, r);
        let turn = nm.perp_dot(nn);
        let convex = if area < 0.0 { turn < 0.0 } else { turn > 0.0 };
        if convex {
            let a0 = nm.y.atan2_st(nm.x);
            let mut da = nn.y.atan2_st(nn.x) - a0;
            while da > PI {
                da -= TAU;
            }
            while da < -PI {
                da += TAU;
            }
            let steps = ((da.abs() / 0.8).ceil() as u32).max(1);
            for s in 0..steps {
                let (t0, t1) = (
                    a0 + da * s as f32 / steps as f32,
                    a0 + da * (s + 1) as f32 / steps as f32,
                );
                let (u0, u1) = (Vec2::new(t0.cos(), t0.sin()), Vec2::new(t1.cos(), t1.sin()));
                for t in [
                    [q + u0 * d, q + u0 * (d + w), q + u1 * d],
                    [q + u0 * (d + w), q + u1 * (d + w), q + u1 * d],
                ] {
                    if (t[1] - t[0]).perp_dot(t[2] - t[0]).abs() > 1e-14 {
                        flat.add_ccw(&t);
                    }
                }
            }
        }
    }
}

/// "newk it" in its letters, as traced from the artwork (leaning and
/// spaced as drawn): `size`
/// sets the ink's height (`LETTER_HEIGHT` × `size`, m), `outline` > 0
/// adds the white line round each letter (a gap of background, then the
/// line; both scale with the letters); centred on the origin (the ink's middle `LETTER_RAISE` × `size`
/// above v = 0). Returns (fill, outline). Not cut along u: the tube
/// decals cut at the facets' creases, and a rim face is a plane on
/// which a letter a few mm wide bends by far less than 0.1 mm.
pub fn lettering(size: f32, outline: f32) -> (Flat, Flat) {
    let letters: Vec<Vec<Vec<Vec2>>> = newkit_lettering::LETTERS
        .iter()
        .map(|(_, cs)| {
            cs.iter()
                .map(|c| c.iter().map(|&(x, y)| Vec2::new(x, y)).collect())
                .collect()
        })
        .collect();
    let (lo, hi) = letters
        .iter()
        .flatten()
        .flatten()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p.y), hi.max(p.y))
        });
    let k = LETTER_HEIGHT * size / (hi - lo);
    let shear =
        |c: &Vec<Vec2>| -> Vec<Vec2> { c.iter().map(|p| Vec2::new(p.x, p.y - lo)).collect() };
    let sheared: Vec<Vec<Vec<Vec2>>> = letters
        .iter()
        .map(|l| l.iter().map(shear).collect())
        .collect();
    let (left, right) = sheared
        .iter()
        .flatten()
        .flatten()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(l, r), p| {
            (l.min(p.x), r.max(p.x))
        });
    let centre = Vec2::new(
        0.5 * (left + right) * k,
        0.5 * LETTER_HEIGHT * size - LETTER_RAISE * size,
    );
    let place = |c: &Vec<Vec2>| -> Vec<Vec2> { c.iter().map(|p| *p * k - centre).collect() };
    let mut line = Flat::default();
    let mut fill = Flat::default();
    for letter in &sheared {
        let placed: Vec<Vec<Vec2>> = letter.iter().map(place).collect();
        let f = fill_contours(&placed);
        fill.add(&f.pts, &f.tris);
        if outline > 0.0 {
            // Only the outside of a letter gets the line (not its counters);
            // the outer contours are those no other contour of the letter
            // encloses.
            for (i, c) in placed.iter().enumerate() {
                let enclosed = placed
                    .iter()
                    .enumerate()
                    .any(|(j, o)| j != i && inside(std::slice::from_ref(o), c[0]));
                if !enclosed {
                    outer_ring(
                        &mut line,
                        &simplified(c, 0.012 * k),
                        OUTLINE_GAP * k,
                        OUTLINE_LINE * k,
                    );
                }
            }
        }
    }
    (fill, line)
}

// --- The logo ----------------------------------------------------------------

/// The "newk it" logo's artwork (`artwork/logos/newkit-logo-outline.svg`:
/// the user's own design, used with permission – the italic magenta
/// lettering, a thin gap in the dark wall colour and a white outline).
const LOGO_SVG: &str = include_str!("../../../artwork/logos/newkit-logo-outline.svg");

/// The logo's layers as flat triangles, bottom first: (sRGB fill, the
/// layer), `width` m wide, centred on the origin, y up; its curves
/// flattened and simplified to `tol` m. `white` keeps the white outline
/// (left out on a white ground, where it does not show).
pub fn logo_layers(width: f32, tol: f32, white: bool) -> Vec<(u32, Flat)> {
    let vb: Vec<f32> = LOGO_SVG
        .split("viewBox=\"")
        .nth(1)
        .and_then(|r| r.split('"').next())
        .unwrap_or("0 0 1 1")
        .split_whitespace()
        .filter_map(|v| v.parse().ok())
        .collect();
    let (x0, y0, w, h) = (vb[0], vb[1], vb[2], vb[3]);
    let k = width / w;
    let at = |x: f32, y: f32| Vec2::new((x - x0 - 0.5 * w) * k, (y0 + 0.5 * h - y) * k);
    let mut out = Vec::new();
    for tag in LOGO_SVG.split("<path").skip(1) {
        let tag = tag.split("/>").next().unwrap_or("");
        let attr = |key: &str| {
            tag.split(&format!(" {key}=\""))
                .nth(1)
                .and_then(|r| r.split('"').next())
                .unwrap_or("")
                .to_string()
        };
        let fill = u32::from_str_radix(attr("fill").trim_start_matches('#'), 16).unwrap_or(0);
        if fill == 0xFFFFFF && !white {
            continue;
        }
        let d = attr("d");
        let mut contours: Vec<Vec<Vec2>> = Vec::new();
        let mut cur: Vec<Vec2> = Vec::new();
        let mut last = Vec2::ZERO;
        // Absolute `M L C Z` commands with spaced numbers.
        let mut it = d.split_whitespace();
        let n = |it: &mut std::str::SplitWhitespace<'_>| {
            it.next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0)
        };
        while let Some(cmd) = it.next() {
            match cmd {
                "M" => {
                    if cur.len() > 2 {
                        contours.push(std::mem::take(&mut cur));
                    }
                    cur.clear();
                    last = at(n(&mut it), n(&mut it));
                    cur.push(last);
                }
                "L" => {
                    last = at(n(&mut it), n(&mut it));
                    cur.push(last);
                }
                "C" => {
                    let c1 = at(n(&mut it), n(&mut it));
                    let c2 = at(n(&mut it), n(&mut it));
                    let e = at(n(&mut it), n(&mut it));
                    for i in 1..=6 {
                        let u = i as f32 / 6.0;
                        let v = 1.0 - u;
                        cur.push(
                            last * (v * v * v)
                                + c1 * (3.0 * v * v * u)
                                + c2 * (3.0 * v * u * u)
                                + e * (u * u * u),
                        );
                    }
                    last = e;
                }
                "Z" => {
                    if cur.len() > 2 {
                        contours.push(std::mem::take(&mut cur));
                    }
                    cur.clear();
                }
                _ => {}
            }
        }
        if cur.len() > 2 {
            contours.push(cur);
        }
        let contours: Vec<Vec<Vec2>> = contours
            .iter()
            .map(|c| simplified(c, tol))
            .filter(|c| c.len() > 2)
            .collect();
        out.push((fill, fill_contours(&contours)));
    }
    out
}

/// A logo layer's fill colour → the livery's paint slot: the magenta
/// letters pink, the gap in the dark ink, the outline white.
pub fn logo_slot(fill: u32) -> &'static str {
    match fill {
        0xFFFFFF => WHITE,
        0x1F2A39 => INK,
        _ => PINK,
    }
}

/// Lays `flat` on a surface through `map` (decal point → surface point
/// and its normal), `lift` above it (a decal on any surface: the
/// Christmas hat's band).
pub fn emit_mapped(shape: &mut Shape, flat: &Flat, lift: f32, map: impl Fn(Vec2) -> (Vec3, Vec3)) {
    emit_with(shape, flat, lift, map);
}

// --- Surfaces ----------------------------------------------------------------

/// A decal's place on a tube's mesh: a drawing board beside the surface
/// ([`Board::drape`] presses the drawing onto the mesh along `side`).
/// Decal u runs along `right`, v along `up`, from `origin`; `right` × `up`
/// = `side`, the direction the drawing is seen from.
#[derive(Debug, Clone, Copy)]
pub struct Board {
    pub origin: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub side: Vec3,
}

/// A flat piece of a tube's mesh seen from a [`Board`]: its corners on the
/// board and in space, their normals.
struct Facet {
    flat: Vec<Vec2>,
    pos: [Vec3; 3],
    nrm: [Vec3; 3],
}

impl Board {
    fn on(&self, p: Vec3) -> Vec2 {
        let v = p - self.origin;
        Vec2::new(v.dot(self.right), v.dot(self.up))
    }

    /// The pieces of `net` that look at the board.
    fn facets(&self, net: &Net) -> Vec<Facet> {
        let mut out = Vec::new();
        for i in 0..net.rows - 1 {
            for k in 0..net.sides {
                let Some(q) = net.quad(i, k) else { continue };
                if q.iter().any(|&v| !net.out[v]) {
                    continue;
                }
                let p = q.map(|v| net.pos[v]);
                let n = q.map(|v| net.nrm[v]);
                let face = (p[2] - p[0]).cross(p[3] - p[1]).normalize_or_zero();
                if face.dot(self.side) < 0.05 {
                    continue;
                }
                // The net draws the quad as two triangles along its shorter
                // diagonal; one flat piece where they lie in a plane.
                let bend = (p[3] - p[0])
                    .dot((p[1] - p[0]).cross(p[2] - p[0]).normalize_or(face))
                    .abs();
                let mut add = |c: &[usize]| {
                    let t = [c[0], c[1], c[2]];
                    let flat: Vec<Vec2> = c.iter().map(|&i| self.on(p[i])).collect();
                    if (flat[1] - flat[0]).perp_dot(flat[2] - flat[0]) > 1e-10 {
                        out.push(Facet {
                            flat,
                            pos: t.map(|i| p[i]),
                            nrm: t.map(|i| n[i]),
                        });
                    }
                };
                if bend < 3e-5 {
                    add(&[0, 1, 2, 3]);
                } else if crate::bikes::surface::first_diagonal(&p) {
                    add(&[0, 1, 2]);
                    add(&[0, 2, 3]);
                } else {
                    add(&[0, 1, 3]);
                    add(&[1, 2, 3]);
                }
            }
        }
        out
    }

    /// Lays `flat` on `net`, `lift` above it: cut at the mesh's edges, each
    /// piece flat on its facet with the surface's own normals, so that the
    /// paint's highlight runs through it.
    pub fn drape(&self, shape: &mut Shape, flat: &Flat, net: &Net, lift: f32) {
        let facets = self.facets(net);
        for t in &flat.tris {
            let tri = t.map(|i| flat.pts[i as usize]);
            let (lo, hi) = (
                tri[0].min(tri[1]).min(tri[2]),
                tri[0].max(tri[1]).max(tri[2]),
            );
            for f in &facets {
                let (a, b) = f
                    .flat
                    .iter()
                    .fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
                if a.x > hi.x || a.y > hi.y || b.x < lo.x || b.y < lo.y {
                    continue;
                }
                let mut poly = tri.to_vec();
                if (tri[1] - tri[0]).perp_dot(tri[2] - tri[0]) < 0.0 {
                    poly.reverse();
                }
                for k in 0..f.flat.len() {
                    let (p, q) = (f.flat[k], f.flat[(k + 1) % f.flat.len()]);
                    let side = |v: Vec2| (q - p).perp_dot(v - p);
                    let mut cut = Vec::with_capacity(poly.len() + 1);
                    for i in 0..poly.len() {
                        let (u, v) = (poly[i], poly[(i + 1) % poly.len()]);
                        let (su, sv) = (side(u), side(v));
                        if su >= 0.0 {
                            cut.push(u);
                        }
                        if (su > 0.0 && sv < 0.0) || (su < 0.0 && sv > 0.0) {
                            cut.push(u.lerp(v, su / (su - sv)));
                        }
                    }
                    poly = cut;
                    if poly.len() < 3 {
                        break;
                    }
                }
                poly.dedup_by(|a, b| a.distance(*b) < 1e-6);
                if poly.len() < 3 {
                    continue;
                }
                let [a, b, c] = [f.flat[0], f.flat[1], f.flat[2]];
                let all = (b - a).perp_dot(c - a);
                let verts: Vec<(Vec3, Vec3)> = poly
                    .iter()
                    .map(|v| {
                        let w = Vec3::new(
                            (b - *v).perp_dot(c - *v),
                            (c - *v).perp_dot(a - *v),
                            (a - *v).perp_dot(b - *v),
                        ) / all;
                        let mix = |q: &[Vec3; 3]| q[0] * w.x + q[1] * w.y + q[2] * w.z;
                        let n = mix(&f.nrm).normalize_or(self.side);
                        (mix(&f.pos) + n * lift, n)
                    })
                    .collect();
                let tris: Vec<[u32; 3]> = (1..verts.len() as u32 - 1)
                    .map(|k| [0, k, k + 1])
                    .filter(|t| {
                        let [a, b, c] = t.map(|i| poly[i as usize]);
                        (b - a).perp_dot(c - a) > 2e-9
                    })
                    .collect();
                if !tris.is_empty() {
                    shape.add_shaded(&verts, &tris);
                }
            }
        }
    }
}

/// A decal on a rim's side wall about `hub`: the wall is straight in
/// section from `foot` to `top` (each: distance from the wheel's middle
/// plane, radius), on the side `side` (−1 / +1) – a flat face where both
/// stand as far out, else a cone. Decal u runs round the rim at the
/// wall's middle (reading left to right seen from that side), v up the
/// wall; the origin at angle `at` (0: straight up, positive towards the
/// rear, +Z).
pub struct RimDecal {
    pub hub: Vec3,
    pub side: f32,
    pub foot: Vec2,
    pub top: Vec2,
    pub at: f32,
}

impl RimDecal {
    fn point(&self, p: Vec2) -> (Vec3, Vec3) {
        let mid = 0.5 * (self.foot + self.top);
        let up = (self.top - self.foot).normalize_or(Vec2::Y);
        // Seen from +X the reader's right is the front (−Z): the angle
        // falls along u; from −X it grows.
        let phi = self.at - self.side * p.x / mid.y;
        let at = mid + up * p.y;
        let radial = Vec3::new(0.0, phi.cos(), phi.sin());
        let q = self.hub + Vec3::X * (self.side * at.x) + radial * at.y;
        // Out of the wall: away from the middle plane, towards the hub
        // where the wall leans in.
        let n = Vec3::X * (self.side * up.y) - radial * up.x;
        (q, n)
    }

    pub fn emit(&self, shape: &mut Shape, flat: &Flat, lift: f32) {
        emit_with(shape, flat, lift, |p| self.point(p));
    }
}

/// Maps `flat` through `map` (decal point → surface point and facet
/// normal) into `shape`, each triangle flat on its facet `lift` above
/// it, its winding facing out.
fn emit_with(shape: &mut Shape, flat: &Flat, lift: f32, map: impl Fn(Vec2) -> (Vec3, Vec3)) {
    for t in &flat.tris {
        let p = t.map(|i| flat.pts[i as usize]);
        if (p[1] - p[0]).perp_dot(p[2] - p[0]).abs() < 1e-12 {
            continue;
        }
        let centroid = (p[0] + p[1] + p[2]) / 3.0;
        let (_, n) = map(centroid);
        let mut q = p.map(|v| map(v).0 + n * lift);
        let face = (q[1] - q[0]).cross(q[2] - q[0]);
        if face.length_squared() < 1e-16 {
            continue;
        }
        if face.dot(n) < 0.0 {
            q.swap(1, 2);
        }
        let base = shape.positions.len() as u32;
        shape.positions.extend(q);
        shape.normals.extend([n; 3]);
        shape.indices.extend([base, base + 1, base + 2]);
    }
}

// --- The pieces of the livery ------------------------------------------------

/// How much of the down tube's depth the word with its outline takes.
const WORD_ON_TUBE: f32 = 0.84;
/// The decal lifts above the surface (m): outline, fill, details.
const LIFT_OUTLINE: f32 = 0.00045;
const LIFT_FILL: f32 = 0.00075;
const LIFT_DETAIL: f32 = 0.001;

/// "newk it" along both sides of the down tube `tube`, on its mesh `net`:
/// hot pink, a light outline, italic, reading from the rear to the front
/// seen from either side (the user's bike: from the head tube down on the
/// left, up on the right), the tops of the letters towards the top tube.
pub fn down_tube_text(p: &mut Parts, net: &Net, tube: &Tube) {
    let (middle, along, front, sec) = tube.frame(0.5);
    // As on the real bike: the word with its outline fills most of the
    // tube's flat side; the length follows from the letters' proportions.
    let xh = WORD_ON_TUBE * (sec.f + sec.r) / (LETTER_HEIGHT * silhouette());
    let (fill, line) = lettering(xh, 1.0);
    // The ink's middle on the side's: half-way down the tube's depth.
    let up = -front;
    let origin = middle + up * (0.5 * (sec.r - sec.f) - LETTER_RAISE * xh);
    for s in [-1.0f32, 1.0] {
        let board = Board {
            origin,
            // From +X the reader's right is the front (−Z): up the tube.
            right: along * s,
            up,
            side: Vec3::X * s,
        };
        board.drape(p.slot(LIGHT), &line, net, LIFT_OUTLINE);
        board.drape(p.slot(PINK), &fill, net, LIFT_FILL);
    }
}

/// The unicorn head on the front of the head tube (its mesh `net`, from
/// `bottom` to `top`, `half` its width at the waist): our own drawing in
/// the style of the user's sticker – a white head facing left with a
/// closed eye, a golden horn, a rainbow mane (pink, yellow, blue, green)
/// curling round the right and under the chin.
pub fn unicorn(p: &mut Parts, net: &Net, bottom: Vec3, top: Vec3, half: f32) {
    let up = (top - bottom).normalize();
    // The tube's front: forward (−Z) square to its axis; seen from there
    // the viewer's right is the bike's left (−X).
    let side = (Vec3::NEG_Z - up * Vec3::NEG_Z.dot(up)).normalize();
    let board = Board {
        origin: bottom.lerp(top, 0.55),
        right: Vec3::NEG_X,
        up,
        side,
    };
    // The drawing's unit: about 7 mm on the aero head tube.
    let unit = (0.34 * half).min(0.0072);
    // The drawing's box centred on the tube's front.
    let d = Vec2::new(-0.285, -0.125);
    let put = |p: &mut Parts, slot: &'static str, f: Flat, lift: f32| {
        board.drape(p.slot(slot), &f.transformed(unit, d * unit), net, lift);
    };
    // The mane: four bands round the back of the head, the pink one
    // curling forward under the chin.
    let c = Vec2::new(0.3, 0.1);
    let arc = |radius: f32, from: f32, to: f32| -> Vec<Vec2> {
        let n = 16;
        (0..=n)
            .map(|k| {
                let t = (from + (to - from) * k as f32 / n as f32).to_radians();
                c + Vec2::new(t.cos(), t.sin()) * radius
            })
            .collect()
    };
    let step = 10.0;
    for (slot, radius) in [(PINK, 1.9f32), (YELLOW, 1.58), (BLUE, 1.26), (GREEN, 0.95)] {
        let mut path = arc(radius, 102.0, -112.0);
        if slot == PINK {
            path.extend([
                Vec2::new(-0.95, -1.55),
                Vec2::new(-1.15, -1.3),
                Vec2::new(-0.95, -1.08),
            ]);
        }
        let mut f = Flat::default();
        f.stroke(&path, 0.17, Ends::Round, step);
        put(p, slot, f, LIFT_OUTLINE);
    }
    // A blue lock over the brow and a pink one by the ears.
    let mut f = Flat::default();
    f.stroke(
        &[
            Vec2::new(-0.55, 1.0),
            Vec2::new(-1.05, 1.08),
            Vec2::new(-1.38, 0.85),
            Vec2::new(-1.3, 0.62),
        ],
        0.09,
        Ends::Round,
        step,
    );
    put(p, BLUE, f, LIFT_DETAIL);
    // The head and the muzzle, the ears.
    let mut head = Flat::default();
    head.ellipse(Vec2::new(-0.4, 0.15), Vec2::new(1.05, 0.95), 0.0, 14);
    head.ellipse(Vec2::new(-1.2, -0.35), Vec2::new(0.6, 0.48), -0.35, 12);
    head.polygon(&[
        Vec2::new(0.0, 0.9),
        Vec2::new(0.32, 1.62),
        Vec2::new(0.6, 0.8),
    ]);
    head.polygon(&[
        Vec2::new(0.4, 0.82),
        Vec2::new(0.78, 1.42),
        Vec2::new(0.88, 0.62),
    ]);
    put(p, WHITE, head, LIFT_FILL);
    // The horn, golden, with its twists.
    let mut horn = Flat::default();
    horn.polygon(&[
        Vec2::new(-0.98, 0.86),
        Vec2::new(-0.42, 1.06),
        Vec2::new(-1.38, 2.08),
    ]);
    put(p, YELLOW, horn, LIFT_DETAIL);
    // The closed eye with its lashes, the nostril and the smile.
    let mut ink = Flat::default();
    ink.stroke(
        &[
            Vec2::new(-0.66, 0.3),
            Vec2::new(-0.42, 0.17),
            Vec2::new(-0.16, 0.3),
        ],
        0.05,
        Ends::Round,
        step,
    );
    for (a, b) in [
        ((-0.58, 0.22), (-0.66, 0.06)),
        ((-0.42, 0.16), (-0.42, 0.0)),
        ((-0.26, 0.22), (-0.18, 0.07)),
        ((-1.0, 1.28), (-0.74, 1.36)),
        ((-1.12, 1.6), (-0.92, 1.67)),
        ((-1.58, -0.36), (-1.5, -0.28)),
        ((-1.38, -0.64), (-1.14, -0.68)),
    ] {
        ink.stroke(
            &[Vec2::new(a.0, a.1), Vec2::new(b.0, b.1)],
            0.035,
            Ends::Round,
            step,
        );
    }
    put(p, INK, ink, LIFT_DETAIL + 0.0002);
}

/// The rim decals on both flat faces of a deep rim (hub `hub`, faces at
/// ±`half_width`, from radius `inner` to `outer`): [`rim_wall`] on a wall
/// that stands straight.
pub fn rim(p: &mut Parts, hub: Vec3, half_width: f32, inner: f32, outer: f32, rear: bool) {
    rim_wall(
        p,
        hub,
        Vec2::new(half_width, inner),
        Vec2::new(half_width, outer),
        rear,
    );
}

/// Where round the rim the word's middle stands in the model's rest
/// position (rad from the top, + to the rear): in front 45° ahead of the
/// top, on the rear wheel behind it – neither the fork nor a seat stay or
/// chain stay crosses it.
pub fn rim_word_at(rear: bool) -> f32 {
    if rear { 0.24 * PI } else { -PI / 4.0 }
}

/// The rim decals on both side walls of a deep rim (hub `hub`; the wall
/// straight in section from `foot` to `top`, each (distance from the
/// middle plane, radius)): "newk it" in its letters
/// ([`rim_word_at`]), and opposite a panel – the front rim's pink with the name
/// small in ink, the rear rim's yellow letters and a small yellow block.
/// The words follow the wall: whole on it, from its foot to its top.
pub fn rim_wall(p: &mut Parts, hub: Vec3, foot: Vec2, top: Vec2, rear: bool) {
    let depth = (top - foot).length();
    let colour = if rear { YELLOW } else { PINK };
    // The word with its outline 0.85 of the wall's height, as on the real
    // bike; the length follows from the letters' proportions.
    let xh = depth * 0.85 / (LETTER_HEIGHT * silhouette());
    let (letters, outline) = lettering(xh, 1.0);
    // A leaning wall is a cone drawn in flat pieces: the decals stand a
    // little higher over it than over a flat face.
    let lift = if (top.x - foot.x).abs() > 1e-6 {
        1.0
    } else {
        0.6
    };
    let word = rim_word_at(rear);
    for side in [-1.0f32, 1.0] {
        let d = RimDecal {
            hub,
            side,
            foot,
            top,
            at: word,
        };
        d.emit(p.slot(LIGHT), &outline, LIFT_OUTLINE * lift);
        d.emit(p.slot(colour), &letters, LIFT_FILL * lift);
        // The panel opposite.
        let panel = RimDecal {
            hub,
            side,
            foot,
            top,
            at: word + PI,
        };
        let len = if rear { 0.03 } else { 0.13 };
        let mut f = Flat::default();
        f.stroke(
            &[Vec2::new(-len * 0.5, 0.0), Vec2::new(len * 0.5, 0.0)],
            depth * 0.36,
            Ends::Square,
            0.008,
        );
        panel.emit(p.slot(colour), &f, LIFT_FILL * lift);
        if !rear {
            let (small, _) = lettering(depth * 0.2, 0.0);
            panel.emit(p.slot(INK), &small, LIFT_FILL * (lift + 0.4));
        }
    }
}

/// The green anodised thru-axle ends and the rotor's lock ring of a hub.
pub fn green_hub(p: &mut Parts, hub: Vec3, disc: bool) {
    for s in [-1.0f32, 1.0] {
        p.slot(ANODISED).tube(
            hub + Vec3::X * s * 0.05,
            hub + Vec3::X * s * 0.062,
            0.011,
            0.01,
            8,
            true,
        );
    }
    if disc {
        p.slot(ANODISED)
            .annulus(hub - Vec3::X * 0.051, Vec3::X, 0.012, 0.021, 0.003, 12);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_letters_are_the_traced_word() {
        let letters = newkit_lettering::LETTERS;
        let chars: String = letters.iter().map(|(c, _)| *c).collect();
        assert_eq!(chars, NAME.replace(' ', ""));
        let counts: Vec<usize> = letters.iter().map(|(_, cs)| cs.len()).collect();
        assert_eq!(counts, [1, 2, 1, 1, 2, 1], "e's counter, i's dot");
        // Only this word's outlines: a few hundred points, no more.
        let points: usize = letters
            .iter()
            .flat_map(|(_, cs)| cs.iter())
            .map(|c| c.len())
            .sum();
        assert!((150..400).contains(&points), "{points} points");
        let all = contours();
        assert_eq!(all.len(), 8);
        let min = all.iter().flatten().fold(Vec2::INFINITY, |m, p| m.min(*p));
        let max = all
            .iter()
            .flatten()
            .fold(Vec2::NEG_INFINITY, |m, p| m.max(*p));
        assert!(min.x.abs() < 1e-3, "the ink starts at 0: {min}");
        assert!(min.y > -0.05 && min.y < 0.01, "on the baseline: {min}");
        assert!(max.y > 1.2 && max.y < 1.4, "k's ascender: {max}");
        assert!(
            max.x > 4.8 && max.x < 5.5,
            "the word as drawn, wide gaps: {max}"
        );
        // Left to right, every contour closed and not degenerate.
        let lefts: Vec<f32> = letters
            .iter()
            .map(|(_, cs)| {
                cs.iter()
                    .flat_map(|c| c.iter())
                    .map(|p| p.0)
                    .fold(f32::INFINITY, f32::min)
            })
            .collect();
        assert!(lefts.windows(2).all(|w| w[0] < w[1]), "{lefts:?}");
        for c in &all {
            assert!(c.len() >= 4 && signed_area(c).abs() > 1e-3);
        }
    }

    fn signed_area(c: &[Vec2]) -> f32 {
        0.5 * (0..c.len())
            .map(|i| c[i].perp_dot(c[(i + 1) % c.len()]))
            .sum::<f32>()
    }

    fn flat_area(f: &Flat) -> f32 {
        f.tris
            .iter()
            .map(|t| {
                let p = t.map(|i| f.pts[i as usize]);
                0.5 * (p[1] - p[0]).perp_dot(p[2] - p[0])
            })
            .sum()
    }

    fn flat_box(f: &Flat) -> (Vec2, Vec2) {
        let min = f.pts.iter().fold(Vec2::INFINITY, |m, p| m.min(*p));
        let max = f.pts.iter().fold(Vec2::NEG_INFINITY, |m, p| m.max(*p));
        (min, max)
    }

    /// The fill covers exactly the letters' ink (counters left open), in
    /// the box the old block letters had; the outline reaches round it.
    #[test]
    fn the_lettering_fills_the_letters_in_their_box() {
        let size = 0.02;
        let (fill, line) = lettering(size, 1.0);
        assert!(fill.tris.iter().all(|t| {
            let p = t.map(|i| fill.pts[i as usize]);
            (p[1] - p[0]).perp_dot(p[2] - p[0]) > 0.0
        }));
        let raw = contours();
        let (lo, hi) = raw
            .iter()
            .flatten()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(l, h), p| {
                (l.min(p.y), h.max(p.y))
            });
        let k = LETTER_HEIGHT * size / (hi - lo);
        let ink: f32 = raw.iter().map(|c| signed_area(c)).sum::<f32>().abs() * k * k;
        let area = flat_area(&fill);
        assert!((area - ink).abs() < ink * 1e-3, "fill {area} vs ink {ink}");
        let (min, max) = flat_box(&fill);
        assert!(
            (min.y + (0.5 * LETTER_HEIGHT - LETTER_RAISE) * size).abs() < 1e-5,
            "{min}"
        );
        assert!(
            (max.y - (0.5 * LETTER_HEIGHT + LETTER_RAISE) * size).abs() < 1e-5,
            "{max}"
        );
        assert!((min.x + max.x).abs() < 1e-5, "centred: {min} {max}");
        let (lmin, lmax) = flat_box(&line);
        let o = OUTLINE_GAP * k;
        assert!(lmin.y < min.y - 0.9 * o && lmax.y > max.y + 0.9 * o);
        assert!(lmin.x < min.x - 0.9 * o && lmax.x > max.x + 0.9 * o);
    }

    /// The rims' letters lie on the rim faces (a hair outside), between
    /// the rim's inner and outer radius, on both sides.
    #[test]
    fn rim_letters_lie_on_the_faces() {
        let hub = Vec3::new(0.0, 0.35, -0.6);
        let (hw, inner, outer) = (0.0125, 0.28, 0.335);
        for rear in [false, true] {
            let mut parts = Parts::new();
            rim(&mut parts, hub, hw, inner, outer, rear);
            let shape = parts.slot(if rear { YELLOW } else { PINK });
            assert!(shape.triangles() > 100);
            let mut sides = [0usize; 2];
            for (p, n) in shape.positions.iter().zip(&shape.normals) {
                let q = *p - hub;
                assert!((q.x.abs() - hw).abs() < 0.001, "off the face: {q}");
                assert!(n.x * q.x > 0.0, "the normal faces out");
                let r = Vec2::new(q.y, q.z).length();
                assert!(r > inner - 0.001 && r < outer + 0.001, "radius {r}");
                sides[usize::from(q.x > 0.0)] += 1;
            }
            assert!(sides[0] > 0 && sides[0] == sides[1]);
        }
    }

    #[test]
    fn strokes_and_splits_keep_the_area() {
        let mut f = Flat::default();
        f.stroke(
            &[
                Vec2::new(0.0, 0.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(1.0, 1.0),
            ],
            0.1,
            Ends::Square,
            0.25,
        );
        let area = |f: &Flat| -> f32 {
            f.tris
                .iter()
                .map(|t| {
                    let p = t.map(|i| f.pts[i as usize]);
                    0.5 * (p[1] - p[0]).perp_dot(p[2] - p[0])
                })
                .sum()
        };
        let a0 = area(&f);
        assert!(a0 > 0.0, "counter-clockwise");
        f.split(0, 0.5);
        f.split(1, 0.3);
        assert!((area(&f) - a0).abs() < 1e-5);
        for t in &f.tris {
            let p = t.map(|i| f.pts[i as usize]);
            for (axis, at) in [(0, 0.5f32), (1, 0.3)] {
                let s: Vec<f32> = p.iter().map(|q| q[axis] - at).collect();
                assert!(
                    s.iter().all(|v| *v >= -1e-6) || s.iter().all(|v| *v <= 1e-6),
                    "a triangle crosses the cut"
                );
            }
        }
    }

    /// Decals lie on the drawn tube: every vertex a hair above a facet of
    /// its mesh, the normals out, the word on both sides as large as drawn.
    #[test]
    fn tube_decals_lie_on_the_mesh() {
        use crate::bikes::surface::{Body, End, grid, oval};
        let a = Vec3::new(0.0, 0.3, 0.1);
        let b = Vec3::new(0.0, 0.75, -0.45);
        for sides in [8, 24] {
            let mut body = Body::default();
            let front = Vec3::new(0.0, -1.0, -1.0);
            body.add(Tube::bar(a, b, front, oval(20.0, 35.0, 2.8), 0.0));
            let net = Net::new(&body, 0, grid(sides, 5, 1.0), [End::Flat(0.0); 2]);
            let mut parts = Parts::new();
            down_tube_text(&mut parts, &net, &body.tubes[0]);
            let shape = parts.slot(PINK);
            assert!(shape.triangles() > 50);
            let mut area = [0.0f32; 2];
            for (t, tri) in shape.indices.chunks(3).zip(shape.tris()) {
                let n = (tri[1] - tri[0]).cross(tri[2] - tri[0]);
                let side = shape.normals[t[0] as usize].x.signum();
                assert!(n.x * side >= 0.0, "faces in");
                // Its area as seen from the side is the drawing's.
                area[usize::from(side > 0.0)] += 0.5 * n.x.abs();
            }
            assert!((area[0] - area[1]).abs() < 0.01 * area[0]);
            let xh = WORD_ON_TUBE * 0.070 / (LETTER_HEIGHT * silhouette());
            let (fill, _) = lettering(xh, 1.0);
            let drawn: f32 = fill
                .tris
                .iter()
                .map(|t| {
                    let p = t.map(|i| fill.pts[i as usize]);
                    0.5 * (p[1] - p[0]).perp_dot(p[2] - p[0]).abs()
                })
                .sum();
            assert!(
                (area[0] / drawn - 1.0).abs() < 0.02,
                "{sides}: the word is whole: {} of {drawn}",
                area[0]
            );
            for (p, n) in shape.positions.iter().zip(&shape.normals) {
                let d = body.distance(*p);
                // A coarse mesh lies up to a few millimetres inside.
                let low = if sides == 8 { -0.004 } else { -0.0004 };
                assert!((low..0.001).contains(&d), "{sides}: {d}");
                assert!(n.x.abs() > 0.05);
            }
        }
    }

    #[test]
    fn the_livery_travels_as_the_frame_colour() {
        let none: Vec<String> = Vec::new();
        assert_eq!(with_paint(none.clone(), None), none);
        assert_eq!(
            with_paint(none.clone(), Some(ocw_core::bike::NEWKIT_LIVERY)),
            vec![PAINT_VARIANT.to_string()]
        );
        assert_eq!(
            with_paint(none.clone(), Some(ocw_core::Rgb(0xFF0000))),
            none
        );
        let frame = vec![FRAME_VARIANT.to_string()];
        assert_eq!(
            with_paint(frame.clone(), Some(ocw_core::Rgb(0xFF0000))),
            vec![FRAME_VARIANT.to_string(), PAINT_PLAIN.to_string()]
        );
        assert_eq!(
            default_paint(FRAME_VARIANT),
            Some(ocw_core::bike::NEWKIT_LIVERY)
        );
        assert_eq!(default_paint("bike-road-aero"), None);
    }
}
