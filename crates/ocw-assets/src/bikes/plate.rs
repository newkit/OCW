//! Flat parts cut from an outline (spec 14 Phase 15, 15T *Drivetrain and
//! brakes*): what a cage's plates, a spider, a chain guard or a calliper's
//! halves are built from. An outline with holes in a plane is extruded and
//! its edges bevelled; curves are shaded round, corners stay corners.
//!
//! The drivetrain is drawn as it is seen from the drive side: the plane's
//! right is the bike's front (−Z), its up is up (+Y), and it looks out
//! along +X ([`Place::side`]).

use std::collections::HashMap;
use std::f32::consts::TAU;

use glam::{Vec2, Vec3};

use crate::mesh::Shape;
use crate::stable::Stable;

/// Where a plane part lies: its origin and which way its right and its up
/// point; it faces `right × up`.
#[derive(Debug, Clone, Copy)]
pub struct Place {
    pub at: Vec3,
    pub right: Vec3,
    pub up: Vec3,
}

impl Place {
    /// The bike seen from the drive side.
    pub fn side(at: Vec3) -> Self {
        Self {
            at,
            right: Vec3::NEG_Z,
            up: Vec3::Y,
        }
    }

    pub fn out(&self) -> Vec3 {
        self.right.cross(self.up)
    }

    /// The point `p` of the plane, `h` in front of it.
    pub fn point(&self, p: Vec2, h: f32) -> Vec3 {
        self.at + self.right * p.x + self.up * p.y + self.out() * h
    }

    fn dir(&self, d: Vec2) -> Vec3 {
        self.right * d.x + self.up * d.y
    }
}

/// The unit vector at angle `a` (rad, from the right, turning left).
pub fn unit(a: f32) -> Vec2 {
    Vec2::new(a.cos(), a.sin())
}

/// `n` points round a circle, turning left.
pub fn circle(c: Vec2, r: f32, n: usize) -> Vec<Vec2> {
    (0..n)
        .map(|i| c + unit(i as f32 / n as f32 * TAU) * r)
        .collect()
}

/// A polygon with its corners rounded: (corner, its radius, points on it).
/// A radius that does not fit is made smaller.
pub fn rounded(corners: &[(Vec2, f32, usize)]) -> Vec<Vec2> {
    let n = corners.len();
    let mut out = Vec::new();
    for i in 0..n {
        let (p, r, k) = corners[i];
        let (a, b) = (corners[(i + n - 1) % n].0, corners[(i + 1) % n].0);
        let (da, db) = ((a - p).normalize_or_zero(), (b - p).normalize_or_zero());
        let half = 0.5 * da.dot(db).clamp(-1.0, 1.0).acos_st();
        if r <= 0.0 || k < 2 || !(0.02..1.55).contains(&half) {
            out.push(p);
            continue;
        }
        let tan = half.sin() / half.cos();
        let most = 0.49 * a.distance(p).min(b.distance(p));
        let along = (r / tan).min(most);
        let r = along * tan;
        let mid = (da + db).normalize_or_zero();
        let c = p + mid * (r / half.sin());
        let (from, to) = (p + da * along - c, p + db * along - c);
        let turn = from.perp_dot(to).atan2_st(from.dot(to));
        let start = from.y.atan2_st(from.x);
        for j in 0..k {
            out.push(c + unit(start + turn * j as f32 / (k - 1) as f32) * r);
        }
    }
    out
}

/// The outline of a rubber band round `circles` (centre, radius), turning
/// left; `step`: the largest turn between two points (rad).
pub fn band(circles: &[(Vec2, f32)], step: f32) -> Vec<Vec2> {
    // The outermost circle in each direction; where it changes, both.
    const FINE: usize = 720;
    let far = |a: f32| {
        let d = unit(a);
        (0..circles.len())
            .max_by(|&i, &j| {
                let at = |k: usize| circles[k].0.dot(d) + circles[k].1;
                at(i).total_cmp(&at(j))
            })
            .unwrap_or(0)
    };
    let mut out: Vec<Vec2> = Vec::new();
    let mut last = (far(0.0), 0.0f32);
    for i in 0..=FINE {
        let a = i as f32 / FINE as f32 * TAU;
        let k = far(a);
        let on = |k: usize| circles[k].0 + unit(a) * circles[k].1;
        if i == 0 || k != last.0 {
            if i > 0 {
                out.push(on(last.0));
            }
            out.push(on(k));
            last = (k, a);
        } else if a - last.1 >= step {
            out.push(on(k));
            last.1 = a;
        }
    }
    // The first and the last point are one, and none stands on another.
    out.dedup_by(|a, b| a.distance(*b) < 1e-4);
    while out.len() > 3 && out[0].distance(out[out.len() - 1]) < 2.5e-4 {
        out.pop();
    }
    out
}

/// How a plate's two faces are made.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Face {
    /// Not there (it lies on another part).
    None,
    /// With a sharp edge.
    Sharp,
    /// With a bevel this wide (m).
    Bevel(f32),
}

impl Face {
    fn bevel(self) -> f32 {
        match self {
            Face::Bevel(b) => b,
            _ => 0.0,
        }
    }
}

/// Edges that turn less than this into each other are shaded as one curve
/// (the cosine of 42°).
const CURVE: f32 = 0.743;

/// Extrudes `outline` with `holes` (any way round) from `back` to `front`
/// (m along the place's out).
pub fn plate(
    s: &mut Shape,
    place: Place,
    outline: &[Vec2],
    holes: &[Vec<Vec2>],
    ends: [f32; 2],
    faces: [Face; 2],
) {
    plate_walled(s, place, outline, holes, holes.len(), ends, faces);
}

/// A thin sheet of many small holes: a [`plate`] with sharp edges whose
/// holes from the one numbered `walled` on have no wall of their own (they
/// are open, their wall is too thin to be seen).
pub fn plate_open(
    s: &mut Shape,
    place: Place,
    outline: &[Vec2],
    holes: &[Vec<Vec2>],
    walled: usize,
    ends: [f32; 2],
) {
    plate_walled(s, place, outline, holes, walled, ends, [Face::Sharp; 2]);
}

fn plate_walled(
    s: &mut Shape,
    place: Place,
    outline: &[Vec2],
    holes: &[Vec<Vec2>],
    walled: usize,
    [back, front]: [f32; 2],
    faces: [Face; 2],
) {
    let area = |c: &[Vec2]| -> f32 {
        (0..c.len())
            .map(|i| c[i].perp_dot(c[(i + 1) % c.len()]))
            .sum()
    };
    let turned = |c: &[Vec2], left: bool| -> Vec<Vec2> {
        let mut v = c.to_vec();
        if (area(c) > 0.0) != left {
            v.reverse();
        }
        v
    };
    // The outline turns left, the holes right: the material is on the left
    // of every edge.
    let mut contours = vec![turned(outline, true)];
    contours.extend(holes.iter().map(|h| turned(h, false)));
    let bevels = faces.map(Face::bevel);
    let mut inner: [Vec<Vec<Vec2>>; 2] = [Vec::new(), Vec::new()];
    for (which, c) in contours.iter().enumerate() {
        let n = c.len();
        let out_of = |i: usize| {
            let d = (c[(i + 1) % n] - c[i % n]).normalize_or(Vec2::X);
            Vec2::new(d.y, -d.x)
        };
        let normals: Vec<Vec2> = (0..n).map(out_of).collect();
        let miter = |i: usize| {
            let (a, b) = (normals[(i + n - 1) % n], normals[i]);
            (a + b) / (1.0 + a.dot(b)).max(0.35)
        };
        for (k, list) in inner.iter_mut().enumerate() {
            list.push((0..n).map(|i| c[i] - miter(i) * bevels[k]).collect());
        }
        if which > walled {
            continue;
        }
        // The edge's normal at each of its ends.
        let at = |edge: usize, end: usize| {
            let next = if end == 0 {
                normals[(edge + n - 1) % n]
            } else {
                normals[(edge + 1) % n]
            };
            let own = normals[edge];
            if own.dot(next) > CURVE {
                (own + next).normalize()
            } else {
                own
            }
        };
        let mut wall = |z: [f32; 2], from: &dyn Fn(usize) -> Vec2, to: &dyn Fn(usize) -> Vec2| {
            // The slope of the band: straight out, or half towards a face.
            let lean = match (z[0] - z[1]).abs() {
                h if h < 1e-7 => return,
                _ => {
                    let (a, b) = (from(0) - to(0), z[1] - z[0]);
                    let run = a.dot(normals[0]) / (1.0f32).max(miter(0).dot(normals[0]));
                    Vec2::new(b, run).normalize_or(Vec2::X)
                }
            };
            let mut verts = Vec::with_capacity(4 * n);
            let mut tris = Vec::with_capacity(2 * n);
            for i in 0..n {
                let j = (i + 1) % n;
                let b = verts.len() as u32;
                for (end, v) in [(0, i), (1, j)] {
                    let m = place.dir(at(i, end)) * lean.x + place.out() * lean.y;
                    verts.push((place.point(from(v), z[0]), m));
                    verts.push((place.point(to(v), z[1]), m));
                }
                tris.push([b, b + 2, b + 3]);
                tris.push([b, b + 3, b + 1]);
            }
            s.add_shaded(&verts, &tris);
        };
        let own = |i: usize| c[i];
        let k = inner[0].len() - 1;
        let (lower, upper) = (&inner[0][k], &inner[1][k]);
        let (z0, z1) = (back + bevels[0], front - bevels[1]);
        wall([back, z0], &|i| lower[i], &own);
        wall([z0, z1], &own, &own);
        wall([z1, front], &own, &|i| upper[i]);
    }
    for (k, (z, facing)) in [(back, -1.0f32), (front, 1.0)].into_iter().enumerate() {
        if faces[k] == Face::None {
            continue;
        }
        let flat = crate::livery::fill_leaning(&inner[k], 0.037);
        let mut of: HashMap<[u32; 2], u32> = HashMap::new();
        let mut verts: Vec<(Vec3, Vec3)> = Vec::new();
        let mut tris = Vec::new();
        for t in &flat.tris {
            let v = t.map(|i| {
                let p = flat.pts[i as usize];
                *of.entry([p.x.to_bits(), p.y.to_bits()]).or_insert_with(|| {
                    verts.push((place.point(p, z), place.out() * facing));
                    verts.len() as u32 - 1
                })
            });
            tris.push(if facing > 0.0 { v } else { [v[0], v[2], v[1]] });
        }
        s.add_shaded(&verts, &tris);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plate is closed (every edge of its triangles has its partner the
    /// other way round), faces out and holds the volume of its outline.
    #[test]
    fn plates_are_closed_and_face_out() {
        let outline = rounded(&[
            (Vec2::new(-0.02, -0.01), 0.004, 4),
            (Vec2::new(0.02, -0.01), 0.004, 4),
            (Vec2::new(0.02, 0.01), 0.0, 1),
            (Vec2::new(-0.02, 0.01), 0.004, 4),
        ]);
        let hole = circle(Vec2::ZERO, 0.005, 12);
        let mut s = Shape::default();
        let place = Place::side(Vec3::new(0.05, 0.3, 0.1));
        plate(
            &mut s,
            place,
            &outline,
            std::slice::from_ref(&hole),
            [-0.001, 0.002],
            [Face::Sharp, Face::Bevel(0.0005)],
        );
        let key = |p: Vec3| (p * 1e6).round().to_array().map(|v| v as i64);
        let mut edges: HashMap<_, i32> = HashMap::new();
        let mut volume = 0.0;
        for (t, n) in s.tris().zip(s.indices.chunks(3)) {
            for k in 0..3 {
                let (a, b) = (key(t[k]), key(t[(k + 1) % 3]));
                *edges.entry((a, b)).or_default() += 1;
                *edges.entry((b, a)).or_default() -= 1;
            }
            let [a, b, c] = t.map(|p| p - place.at);
            volume += a.cross(b).dot(c) / 6.0;
            let face = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
            for &i in n {
                let m = s.normals[i as usize];
                assert!(face == Vec3::ZERO || face.dot(m) > 0.85, "{face} {m}");
            }
        }
        assert!(edges.values().all(|v| *v == 0), "an open edge");
        let full = (0.04 * 0.02 - 0.5 * 12.0 * 0.005f32.powi(2) * (TAU / 12.0).sin()) * 0.003;
        assert!((volume / full - 1.0).abs() < 0.03, "{volume} {full}");
    }

    /// A band lies round its circles.
    #[test]
    fn a_band_lies_round_its_circles() {
        let c = [(Vec2::ZERO, 0.02), (Vec2::new(0.05, -0.03), 0.012)];
        let b = band(&c, 0.4);
        assert!((10..40).contains(&b.len()), "{}", b.len());
        for p in &b {
            let d = c.map(|(q, r)| p.distance(q) - r);
            assert!(d[0].min(d[1]).abs() < 1e-5, "{d:?}");
            assert!(d.iter().all(|d| *d > -1e-5));
        }
    }
}
