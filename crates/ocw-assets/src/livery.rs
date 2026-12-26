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
//! Decals lie on the drawn surface: a tube is a prism of `sides` facets,
//! so every decal triangle is clipped at the facets' edges and laid flat
//! on its facet, a hair above it; a rim face is a plane.

use crate::stable::Stable;
use std::f32::consts::{PI, TAU};

use glam::{Vec2, Vec3};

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
    use spade::{ConstrainedDelaunayTriangulation, Point2, Triangulation};
    let mut cdt = ConstrainedDelaunayTriangulation::<Point2<f64>>::new();
    for c in contours {
        let handles: Vec<_> = c
            .iter()
            .map(|p| {
                cdt.insert(Point2::new(f64::from(p.x), f64::from(p.y)))
                    .expect("a finite point")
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
        let tri = face
            .vertices()
            .map(|v| Vec2::new(v.position().x as f32, v.position().y as f32));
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

/// The drawn cross-section of a frame tube: a polygon of `n` corners on
/// the ellipse with half-axes `a` along `e1` and `b` along `e2` (the
/// vertices `a cos θ e1 + b sin θ e2`, θ = 2πk/n – `Shape::loft`).
#[derive(Debug, Clone, Copy)]
pub struct Section {
    pub e1: Vec3,
    pub e2: Vec3,
    pub a: f32,
    pub b: f32,
    pub n: u32,
}

impl Section {
    /// The section of `frame_tube(a → b, r, aero, sides)` (bikes.rs): an
    /// ellipse with `r` across the bike (X) and `r·aero` in its plane, or
    /// a circle (its loft's own start direction).
    pub fn of_tube(axis: Vec3, r: f32, aero: f32, sides: u32) -> Self {
        let d = axis.normalize();
        if (aero - 1.0).abs() < 0.05 {
            let u = d.any_orthonormal_vector();
            Self {
                e1: u,
                e2: d.cross(u),
                a: r,
                b: r,
                n: sides,
            }
        } else {
            let u = (Vec3::X - d * Vec3::X.dot(d)).normalize();
            Self {
                e1: u,
                e2: d.cross(u),
                a: r,
                b: r * aero,
                n: sides,
            }
        }
    }

    fn corner(&self, k: u32) -> Vec2 {
        let t = (k % self.n) as f32 / self.n as f32 * TAU;
        Vec2::new(self.a * t.cos(), self.b * t.sin())
    }

    fn to3(&self, p: Vec2) -> Vec3 {
        self.e1 * p.x + self.e2 * p.y
    }

    fn to2(&self, v: Vec3) -> Vec2 {
        Vec2::new(v.dot(self.e1), v.dot(self.e2))
    }

    /// The point of the section's outline on the side `side` (a direction
    /// across the tube) whose coordinate along `across` (⟂ `side`) is
    /// `c`, and its facet's outward normal (both 3D, from the axis).
    pub fn at(&self, side: Vec3, across: Vec3, c: f32) -> (Vec3, Vec3) {
        let (s2, a2) = (self.to2(side).normalize(), self.to2(across).normalize());
        // Within the outline's extent on that side.
        let (lo, hi) = (0..self.n)
            .map(|k| self.corner(k))
            .filter(|p| p.dot(s2) > -1e-6)
            .fold((f32::MAX, f32::MIN), |(lo, hi), p| {
                (lo.min(p.dot(a2)), hi.max(p.dot(a2)))
            });
        let c = c.clamp(lo, hi);
        let mut best: Option<(f32, Vec2, Vec2)> = None;
        for k in 0..self.n {
            let (p, q) = (self.corner(k), self.corner(k + 1));
            let (cp, cq) = (p.dot(a2), q.dot(a2));
            let (lo, hi) = (cp.min(cq), cp.max(cq));
            if c < lo - 1e-7 || c > hi + 1e-7 || (hi - lo) < 1e-9 {
                continue;
            }
            let mid = (p + q) * 0.5;
            let facing = mid.normalize().dot(s2);
            if facing <= 0.0 || best.is_some_and(|(f, _, _)| f >= facing) {
                continue;
            }
            let t = ((c - cp) / (cq - cp)).clamp(0.0, 1.0);
            let e = q - p;
            let mut nrm = Vec2::new(e.y, -e.x).normalize();
            if nrm.dot(mid) < 0.0 {
                nrm = -nrm;
            }
            best = Some((facing, p.lerp(q, t), nrm));
        }
        let (_, p, nrm) = best.expect("a facet on that side");
        (self.to3(p), self.to3(nrm).normalize())
    }

    /// The across-coordinates of the corners on the side `side` (where a
    /// decal must be cut so that each piece lies on one facet).
    pub fn creases(&self, side: Vec3, across: Vec3) -> Vec<f32> {
        let (s2, a2) = (self.to2(side).normalize(), self.to2(across).normalize());
        (0..self.n)
            .map(|k| self.corner(k))
            .filter(|p| p.dot(s2) > -1e-6)
            .map(|p| p.dot(a2))
            .collect()
    }
}

/// A decal on the side of a straight tube: decal u runs along `along`
/// (a unit vector along the tube), v along `across`; the origin is
/// `origin` on the axis.
pub struct TubeDecal {
    pub origin: Vec3,
    pub along: Vec3,
    pub side: Vec3,
    pub across: Vec3,
    pub section: Section,
}

impl TubeDecal {
    fn point(&self, p: Vec2) -> (Vec3, Vec3) {
        let (q, n) = self.section.at(self.side, self.across, p.y);
        (self.origin + self.along * p.x + q, n)
    }

    /// Lays `flat` on the tube, `lift` above it, into `shape`.
    pub fn emit(&self, shape: &mut Shape, flat: &Flat, lift: f32) {
        let mut f = flat.clone();
        for c in self.section.creases(self.side, self.across) {
            f.split(1, c);
        }
        emit_with(shape, &f, lift, |p| self.point(p));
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

/// The decal lifts above the surface (m): outline, fill, details.
const LIFT_OUTLINE: f32 = 0.0004;
const LIFT_FILL: f32 = 0.0007;
const LIFT_DETAIL: f32 = 0.001;

/// "newk it" along both sides of the down tube (from `a`, the bottom
/// bracket end, to `b`), on a tube of radius `r` and depth ratio `aero`
/// drawn with `sides` facets: hot pink, a light outline, italic, reading
/// from the rear to the front seen from either side (the user's bike:
/// from the head tube down on the left, up on the right), the tops of
/// the letters towards the top tube.
pub fn down_tube_text(p: &mut Parts, a: Vec3, b: Vec3, r: f32, aero: f32, sides: u32) {
    let section = Section::of_tube(b - a, r, aero, sides);
    let along = (b - a).normalize();
    // As on the real bike: the word with its outline fills 88 % of the
    // tube's visible side (2 b), 68 mm on the aero tube; the length
    // follows from the letters' proportions.
    let xh = 1.76 * section.b / (LETTER_HEIGHT * silhouette());
    let (fill, line) = lettering(xh, 1.0);
    // Up: the side of the section towards the top tube.
    let up0 = (Vec3::Y - along * Vec3::Y.dot(along)).normalize();
    // Centred along the tube, between the head tube and the bottom bracket.
    let origin = a.lerp(b, 0.5);
    for s in [-1.0f32, 1.0] {
        let side = Vec3::X * s;
        let decal = TubeDecal {
            origin,
            // From +X the reader's right is the front (−Z): up the tube.
            along: along * s,
            side,
            across: up0,
            section,
        };
        decal.emit(p.slot(LIGHT), &line, LIFT_OUTLINE);
        decal.emit(p.slot(PINK), &fill, LIFT_FILL);
    }
}

/// The unicorn head on the front of the head tube (from `bottom` to
/// `top`, radius `r`, depth ratio `aero`, `sides` facets): our own
/// drawing in the style of the user's sticker – a white head facing
/// left with a closed eye, a golden horn, a rainbow mane (pink, yellow,
/// blue, green) curling round the right and under the chin.
pub fn unicorn(p: &mut Parts, bottom: Vec3, top: Vec3, r: f32, aero: f32, sides: u32) {
    let section = Section::of_tube(top - bottom, r, aero, sides);
    let up = (top - bottom).normalize();
    // The tube's front: forward (−Z) square to its axis.
    let front = (Vec3::NEG_Z - up * Vec3::NEG_Z.dot(up)).normalize();
    // Seen from the front the viewer's right is the bike's left (−X).
    let right = (Vec3::NEG_X - up * Vec3::NEG_X.dot(up)).normalize();
    // The drawing's unit: about 7 mm on the aero head tube.
    let unit = (0.34 * section.a).min(0.0072);
    let centre = bottom.lerp(top, 0.55);
    // A decal on the front: u to the viewer's right, v up the tube.
    let decal = TubeDecalFront {
        inner: TubeDecal {
            origin: centre,
            along: up,
            side: front,
            across: right,
            section,
        },
    };
    // The drawing's box centred on the tube's front.
    let d = Vec2::new(-0.285, -0.125);
    let put = |p: &mut Parts, slot: &'static str, f: Flat, lift: f32| {
        decal.emit(p.slot(slot), &f.transformed(unit, d * unit), lift);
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

/// [`TubeDecal`] on the front of a tube (the creases cut across u).
struct TubeDecalFront {
    inner: TubeDecal,
}

impl TubeDecalFront {
    fn emit(&self, shape: &mut Shape, flat: &Flat, lift: f32) {
        let t = &self.inner;
        let mut f = flat.clone();
        for c in t.section.creases(t.side, t.across) {
            f.split(0, c);
        }
        emit_with(shape, &f, lift, |p| {
            let (q, n) = t.section.at(t.side, t.across, p.x);
            (t.origin + t.along * p.y + q, n)
        });
    }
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

/// The rim decals on both side walls of a deep rim (hub `hub`; the wall
/// straight in section from `foot` to `top`, each (distance from the
/// middle plane, radius)): "newk it" in its letters round the upper
/// front, and opposite a panel – the front rim's pink with the name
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
    for side in [-1.0f32, 1.0] {
        // The letters round the upper front (45° ahead of the top).
        let d = RimDecal {
            hub,
            side,
            foot,
            top,
            at: -PI / 4.0,
        };
        d.emit(p.slot(LIGHT), &outline, LIFT_OUTLINE * lift);
        d.emit(p.slot(colour), &letters, LIFT_FILL * lift);
        // The panel opposite, low behind.
        let panel = RimDecal {
            hub,
            side,
            foot,
            top,
            at: 3.0 * PI / 4.0,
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

/// The fork's pink inner faces: a pink strip along the inside of each
/// blade (centre line `path`, radii `radii`, `side` −1 / +1).
pub fn fork_inner(p: &mut Parts, path: &[Vec3], radii: &[f32], side: f32, sides: u32) {
    let inner: Vec<Vec3> = path
        .iter()
        .zip(radii)
        .map(|(c, r)| *c - Vec3::X * side * r * 0.42)
        .collect();
    let r: Vec<f32> = radii.iter().map(|r| r * 0.62).collect();
    p.slot(PINK).sweep(&inner, &r, sides, true);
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

    /// Decals lie on the drawn tube: every vertex on (a hair above) a
    /// facet of the polygonal section, the normals out.
    #[test]
    fn tube_decals_lie_on_the_facets() {
        let a = Vec3::new(0.0, 0.3, 0.1);
        let b = Vec3::new(0.0, 0.75, -0.45);
        let (r, aero) = (0.0184, 2.1);
        let mut parts = Parts::new();
        down_tube_text(&mut parts, a, b, r, aero, 8);
        let s = Section::of_tube(b - a, r, aero, 8);
        let axis = (b - a).normalize();
        let shape = parts.slot(PINK);
        assert!(shape.triangles() > 50);
        for (p, n) in shape.positions.iter().zip(&shape.normals) {
            let q = *p - a;
            let q = q - axis * q.dot(axis);
            let c = Vec2::new(q.dot(s.e1), q.dot(s.e2));
            // Within the ellipse's bounding box, outside the polygon's
            // inscribed circle; the normal points away from the axis.
            assert!(c.x.abs() <= s.a + 0.002 && c.y.abs() <= s.b + 0.002);
            assert!(n.dot(q) > 0.0);
            assert!(q.length() > s.a * 0.7);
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
