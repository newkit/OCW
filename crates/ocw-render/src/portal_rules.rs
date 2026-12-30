//! The portals close (spec 3.2 *Tunnels*, *The portals close*, 2026-12-24):
//! from a rider's eye in the last metres of a tunnel and in the first in
//! front of it, no line of sight leaves between the lining, the frame, the
//! floor, the walls and the ground. The terrain is a height grid cut open
//! round a portal and drawn from above only: where something is missing
//! round the cut, the sky shows through the hill (the Steg tunnel's upper
//! end: a strip a metre wide on both sides, blue at its foot).
//!
//! [`measure_portals`] casts rays all round against what both apps draw:
//! the tunnels' meshes, the road's and the terrain with its cut.
//! `world-builder walls-check` fails a package with such a gap
//! (`portal.gap`, I25).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bevy::prelude::*;
use ocw_world::package::{TileKey, WorldPackage};
use ocw_world::tunnels::mouth::{Mouth, Next, roofed};
use ocw_world::tunnels::space::{Roof, Volume};
use ocw_world::tunnels::{AxisSample, FRAME_M};

use crate::road_rules::{RuleFinding, RuleReport, Who};
use crate::tunnel::PackageTunnel;
use crate::tunnel_cut::{TunnelCut, inside, structure_cut_pieces};

/// The key of a gap at a portal; `value` is the share of the rays (%).
pub const GAP: &str = "portal.gap";
/// … and what a portal draws over the road in front of it.
pub const ON_ROAD: &str = "portal.on_road";
/// Another tunnel's tube standing on the road in front of a portal (twin
/// tunnels in each other as mapped; listed, spec 4.8.6 Q2).
pub const TUBES: &str = "portal.tubes";
/// The tube's outside in the open behind a portal's frame, with the earth
/// drawn over it ([`crate::portal_earth`]); `value` in m², `samples` what the
/// terrain alone leaves. Listed from
/// [`BARE_LEAST_M2`] (another road over or right beside the tube leaves the
/// earth no room).
pub const BARE: &str = "portal.bare";
/// The earth over a tunnel's end that ends in the air, or a wall beside the
/// frame far down a cliff ([`crate::portal_earth::rims`]); `value` in m.
pub const RIM: &str = "portal.rim";
/// A roof out of the ground under a road that crosses over it
/// ([`ocw_world::tunnels::crossed`]); `value` in m.
pub const CROSSED: &str = "portal.crossed";
/// Less than this is the seam at the frame (m²).
pub const BARE_LEAST_M2: f64 = 3.0;
/// Looked for this high over and deep under the road (m), up to this far
/// beside its edge's inside.
const LAYER_M: f32 = 0.5;
const EDGE_IN_M: f64 = 0.15;
/// The eyes stand so far in front of the portal's plane (negative: in the
/// tunnel; m) …
const EYES_M: [f64; 11] = [-8.0, -5.0, -3.0, -1.5, -0.5, 0.3, 1.0, 2.0, 4.0, 7.0, 11.0];
/// … this high over the road …
const EYE_UP_M: f64 = 1.5;
/// … and this share of the road's half width beside its centre.
const EYES_ACROSS: [f64; 2] = [-0.6, 0.6];
/// The rays' directions: every so many degrees round, and these up.
const ROUND_DEG: usize = 6;
const UP_DEG: [f32; 10] = [-50.0, -28.0, -14.0, -5.0, 3.0, 12.0, 24.0, 38.0, 56.0, 76.0];
/// How far a ray is followed (m), and its steps through the ground.
const FAR_M: f32 = 25.0;
const STEP_M: f32 = 0.1;
/// A ray counts only when its neighbours this far beside it (radians) leave
/// too: the seam between two faces is no gap.
const WIDTH_RAD: f32 = 0.004;
/// A tunnel's inside reaches this far in front of its portal's plane (the
/// frame's depth and a little; m).
const FRONT_M: f64 = 0.8;
/// A gap with something drawn this close behind it is a seam, no gap (m).
const SEAM_M: f32 = 0.3;
/// What leaves farther than this into the tunnel from the portal's plane is
/// not the portal's (a fork in the hill, the next portal; m).
const DEEP_M: f64 = 10.0;
/// Nor is what leaves farther than this past the walls in front of it (an
/// opening under another road; m).
const PAST_M: f64 = 2.0;
/// Fewer rays than this (of some 13,000) are no gap: an opening of a few
/// centimetres in a corner.
const LEAST_RAYS: usize = 3;
/// The tunnels within this distance of a portal are drawn there (m).
const NEAR_M: f64 = 45.0;

/// What is drawn round a portal.
pub struct Scene<'a> {
    pub tris: Vec<[Vec3; 3]>,
    pub cut: TunnelCut,
    /// The insides of the tunnels there.
    pub volumes: Vec<Volume>,
    /// Their mouths, with their tunnel's edge: a ray may leave through any.
    pub mouths: Vec<(u32, Mouth)>,
    /// The rooms in front of the portals that share an opening
    /// ([`shared_openings`]): a ray may leave the one's tube through the
    /// other's.
    pub shared: crate::tunnel_clear::Cutter,
    pub ground: &'a dyn Fn(f64, f64) -> Option<f64>,
}

/// Where a point of a ray is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Tube,
    /// In the terrain's cut, under the ground's surface.
    Cut,
    Ground,
    Air,
}

/// What a ray left through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Leak {
    /// Out of the cut into the ground: nothing closes it there.
    Ground,
    /// Out of the tube into the open.
    Tube,
}

fn hit_tri(o: Vec3, d: Vec3, t: &[Vec3; 3]) -> Option<f32> {
    let (e1, e2) = (t[1] - t[0], t[2] - t[0]);
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let s = o - t[0];
    let u = s.dot(p) / det;
    let q = s.cross(e1);
    let v = d.dot(q) / det;
    const E: f32 = 1e-4;
    if u < -E || v < -E || u + v > 1.0 + E {
        return None;
    }
    let l = e2.dot(q) / det;
    (l > 1e-3).then_some(l)
}

impl Scene<'_> {
    /// Whether `p` lies in a tunnel, behind that tunnel's mouths' planes
    /// (the volumes have round ends that reach a little past them).
    fn in_tube(&self, p: Vec3) -> bool {
        self.in_tube_but(None, p)
    }

    /// The same without the tunnel of edge `but`.
    fn in_tube_but(&self, but: Option<u32>, p: Vec3) -> bool {
        let q = [f64::from(p.x), f64::from(p.y), f64::from(p.z)];
        let of = self.volumes.iter().filter(|v| Some(v.edge) != but);
        of.into_iter().any(|v| {
            // (Its round ends reach past a bend, no further.)
            let (l, t) = {
                let (x, z) = (v.b[0] - v.a[0], v.b[1] - v.a[1]);
                let l = x.hypot(z).max(1e-9);
                (l, ((q[0] - v.a[0]) * x + (q[2] - v.a[1]) * z) / l)
            };
            v.contains(q)
                && (-v.half / 2.0..=l + v.half / 2.0).contains(&t)
                && !self.mouths.iter().any(|(edge, m)| {
                    *edge == v.edge
                        && m.road.first().is_some_and(|x| {
                            let d = [q[0] - x.p[0], q[2] - x.p[1]];
                            (0.0..=FRONT_M + 1.0 + x.half / 2.0)
                                .contains(&(d[0] * x.dir[0] + d[1] * x.dir[1]))
                                && d[0].hypot(d[1]) < 2.0 * x.half
                        })
                })
        })
    }

    /// Whether `p` lies in a mouth's opening.
    fn at_mouth(&self, p: Vec3) -> bool {
        self.mouths.iter().any(|(_, m)| {
            m.road.first().is_some_and(|x| {
                let d = [f64::from(p.x) - x.p[0], f64::from(p.z) - x.p[1]];
                (d[0] * x.dir[0] + d[1] * x.dir[1]).abs() < 1.2 && d[0].hypot(d[1]) < x.half + 0.5
            })
        })
    }

    /// Follows the ray from `o` along unit `d` to the first thing drawn;
    /// where it leaves through a gap: how and where. What is drawn within
    /// [`SEAM_M`] behind the place closes it.
    pub fn leak(&self, o: Vec3, d: Vec3) -> Option<(Leak, Vec3)> {
        let hit = self
            .tris
            .iter()
            .filter_map(|t| hit_tri(o, d, t))
            .fold(FAR_M, f32::min);
        // Where the ray is: in a tunnel, in the cut under the ground's
        // surface, in the ground, or in the open over it.
        let place = |p: Vec3| {
            let g = (self.ground)(f64::from(p.x), f64::from(p.z));
            if self.in_tube(p) {
                Place::Tube
            } else if g.is_none_or(|g| f64::from(p.y) >= g - 0.02) {
                Place::Air
            } else if inside(p, &self.cut) {
                Place::Cut
            } else {
                Place::Ground
            }
        };
        let mut before = place(o);
        // A way out that nothing has closed yet: how, where, how far on.
        let mut open: Option<(Leak, Vec3, f32)> = None;
        let mut t = STEP_M;
        while t < hit {
            let p = o + d * t;
            let now = place(p);
            match (before, now) {
                // From above the ground is drawn.
                (Place::Air, Place::Ground) => return None,
                (Place::Tube | Place::Cut, Place::Ground) => {
                    open = open.or(Some((Leak::Ground, p, t)));
                }
                (Place::Tube, Place::Air)
                    if !self.at_mouth(p) && !self.shared.holds(p.as_dvec3(), 0.0) =>
                {
                    open = open.or(Some((Leak::Tube, p, t)));
                }
                (Place::Ground, Place::Air) => return open.map(|x| (x.0, x.1)),
                (_, Place::Tube | Place::Cut) => open = None,
                _ => {}
            }
            if let Some((k, at, from)) = open
                && t - from > SEAM_M
            {
                return Some((k, at));
            }
            before = now;
            t += STEP_M;
        }
        None
    }

    /// [`Self::leak`] with the rays right beside it.
    fn wide_leak(&self, o: Vec3, d: Vec3) -> Option<(Leak, Vec3)> {
        let found = self.leak(o, d)?;
        let side = d.cross(Vec3::Y).normalize_or(Vec3::X);
        let up = side.cross(d);
        for (a, b) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            self.leak(o, (d + (side * a + up * b) * WIDTH_RAD).normalize())?;
        }
        Some(found)
    }

    /// The rays that leave through a gap at mouth `m` of tunnel `t`, of how
    /// many.
    pub fn gaps(&self, t: &PackageTunnel, m: &Mouth) -> (Vec<(Leak, Vec3, f64)>, usize) {
        let (mut out, mut rays) = (Vec::new(), 0);
        for e in EYES_M {
            let Some(x) = eye_at(t, m, e) else { continue };
            for across in EYES_ACROSS {
                let l = across * (x.half - ocw_world::tunnels::SIDE_M);
                let q = x.at(l);
                let o = Vec3::new(q[0] as f32, (x.road_y + EYE_UP_M) as f32, q[1] as f32);
                // (Where a road turns off right at the portal, its inner
                // side passes behind the frame: nobody looks from there.)
                if e > 0.0 && along(m, o) < 0.0 {
                    continue;
                }
                for a in (0..360).step_by(ROUND_DEG) {
                    let a = (a as f32 + 0.7).to_radians();
                    for up in UP_DEG {
                        let up = up.to_radians();
                        let d = Vec3::new(a.cos() * up.cos(), up.sin(), a.sin() * up.cos());
                        rays += 1;
                        if let Some((k, p)) = self.wide_leak(o, d)
                            && (-DEEP_M..m.approach_m() + PAST_M).contains(&along(m, p))
                        {
                            out.push((k, p, e));
                        }
                    }
                }
            }
        }
        (out, rays)
    }
}

/// A wall across the lane is looked for at these heights over the road (m),
/// and this far on from the end of the road in front of a portal.
const ACROSS_UP_M: [f32; 3] = [0.3, 1.0, 2.0];
const AHEAD_M: f64 = 4.0;

/// Where the floor or the walls a portal draws (`structure`) lie over the
/// road's surface (`road`) in front of mouth `m`: how many of the places
/// looked at, and the worst with its height (m) and whose it is. `out`: the
/// way out of its frame as drawn ([`drawn_out`]); behind the frame the
/// lining's floor is the road.
fn over_the_road(
    m: &Mouth,
    width: f64,
    out: [f64; 2],
    structure: &[(u32, Vec<[Vec3; 3]>)],
    road: &[[Vec3; 3]],
) -> (usize, Option<(Vec3, f32, u32)>) {
    let top = |o: Vec3, tris: &[[Vec3; 3]]| {
        tris.iter()
            .filter_map(|t| hit_tri(o, Vec3::NEG_Y, t))
            .filter(|h| *h < 2.0 * LAYER_M)
            .min_by(f32::total_cmp)
            .map(|h| o.y - h)
    };
    let half = (width / 2.0 - EDGE_IN_M).max(0.1);
    let (mut n, mut worst) = (0, None::<(Vec3, f32, u32)>);
    let on = &m.road[..m.on_road.min(m.road.len())];
    for w in on.windows(2).filter(|w| w[0].s <= m.approach_m()) {
        for k in 0..4 {
            let t = (f64::from(k) + 0.5) / 4.0;
            let mix = |i: usize| w[0].p[i] + (w[1].p[i] - w[0].p[i]) * t;
            let y = (w[0].road_y + (w[1].road_y - w[0].road_y) * t) as f32;
            for l in -4..=4 {
                let l = f64::from(l) / 4.0 * half;
                let side = [-w[0].dir[1] * l, w[0].dir[0] * l];
                let o = Vec3::new(
                    (mix(0) + side[0]) as f32,
                    y + LAYER_M,
                    (mix(1) + side[1]) as f32,
                );
                // (Where a road turns off right at the portal, its inner
                // side passes behind the frame.)
                let p0 = m.road[0].p;
                let from = [f64::from(o.x) - p0[0], f64::from(o.z) - p0[1]];
                if along(m, o).min(from[0] * out[0] + from[1] * out[1]) < 0.05 {
                    continue;
                }
                let highest = structure
                    .iter()
                    .filter_map(|(i, t)| Some((top(o, t)?, *i)))
                    .max_by(|a, b| a.0.total_cmp(&b.0));
                if let (Some((s, i)), Some(r)) = (highest, top(o, road))
                    && s > r + 0.003
                {
                    n += 1;
                    if worst.is_none_or(|x| s - r > x.1) {
                        worst = Some((Vec3::new(o.x, s, o.z), s - r, i));
                    }
                }
            }
        }
    }
    // A wall across a lane: looked for along the road, and a little on from
    // where it ends.
    let mut line: Vec<([f64; 2], f64, [f64; 2])> = on
        .iter()
        .filter(|x| x.s <= m.approach_m() + PAST_M)
        .map(|x| (x.p, x.road_y, x.dir))
        .collect();
    if let Some(&(p, y, d)) = line.last() {
        let grade = line.len().checked_sub(2).map_or(0.0, |i| y - line[i].1);
        line.push((
            [p[0] + d[0] * AHEAD_M, p[1] + d[1] * AHEAD_M],
            y + grade * AHEAD_M,
            d,
        ));
    }
    for w in line.windows(2) {
        for l in -4..=4 {
            let l = f64::from(l) / 4.0 * half;
            for up in ACROSS_UP_M {
                let at = |x: &([f64; 2], f64, [f64; 2])| {
                    let q = [x.0[0] - w[0].2[1] * l, x.0[1] + w[0].2[0] * l];
                    Vec3::new(q[0] as f32, x.1 as f32 + up, q[1] as f32)
                };
                let (o, to) = (at(&w[0]), at(&w[1]));
                if along(m, o) < 0.05 {
                    continue;
                }
                let d = (to - o).normalize_or_zero();
                for (i, tris) in structure {
                    for h in tris.iter().filter_map(|t| hit_tri(o, d, t)) {
                        if h > o.distance(to) {
                            continue;
                        }
                        n += 1;
                        if worst.is_none_or(|x| up > x.1) {
                            worst = Some((o + d * h, up, *i));
                        }
                    }
                }
            }
        }
    }
    (n, worst)
}

/// Whether triangle `v` of a tunnel belongs to what stands in front of one
/// of its `mouths` (floor, walls), not to its tube.
fn in_front(mouths: &[Mouth], v: &[Vec3; 3]) -> bool {
    let c = (v[0] + v[1] + v[2]) / 3.0;
    mouths.iter().any(|m| {
        let Some(x) = m.road.first() else {
            return false;
        };
        let off = (f64::from(c.x) - x.p[0]).hypot(f64::from(c.z) - x.p[1]);
        along(m, c) > FRAME_M && off < m.approach_m() + x.half + 2.0
    })
}

/// The way out of mouth `m` of `t` as its frame is drawn: where the road
/// bends at the portal its plane stands between the two directions
/// ([`crate::tunnel_mesh::axis_point_at`]), a few degrees off the mouth's.
fn drawn_out(t: &PackageTunnel, m: &Mouth) -> [f64; 2] {
    let r = crate::tunnel_mesh::axis_point_at(&t.axis(), m.s).right;
    let d = [f64::from(r.y), -f64::from(r.x)];
    let on = (m.road.first()).is_none_or(|x| d[0] * x.dir[0] + d[1] * x.dir[1] >= 0.0);
    if on { d } else { d.map(|v| -v) }
}

/// How far `p` lies in front of `m`'s plane (m).
fn along(m: &Mouth, p: Vec3) -> f64 {
    m.road.first().map_or(0.0, |x| {
        (f64::from(p.x) - x.p[0]) * x.dir[0] + (f64::from(p.z) - x.p[1]) * x.dir[1]
    })
}

/// The road `e` metres in front of mouth `m` of `t` (negative: in the
/// tunnel).
fn eye_at(t: &PackageTunnel, m: &Mouth, e: f64) -> Option<AxisSample> {
    let near = |l: &[AxisSample], s: f64| {
        l.iter()
            .min_by(|a, b| (a.s - s).abs().total_cmp(&(b.s - s).abs()))
            .copied()
            .filter(|x| (x.s - s).abs() < 1.5)
    };
    if e < 0.0 {
        near(&t.samples, m.s - m.out * -e)
    } else {
        near(m.road.get(..m.on_road)?, e)
    }
}

/// Whether a volume is closed all round: not a gallery, whose valley side is
/// open, nor the cut in front of a portal.
fn closed(v: &Volume) -> bool {
    match v.roof {
        Roof::Arch => true,
        Roof::Flat(h) => h != ocw_world::tunnels::GALLERY_ROOF_M,
        Roof::Sky => false,
    }
}

/// A portal shares its opening with another tunnel over so much of its road
/// at most (m).
const SHARED_M: f64 = 15.0;

/// The rooms over the roads right in front of the portals near portal `m`
/// that come out inside another one of `tunnels` (`inside`: whether a place
/// is in the roofed part of one other than `t`): tunnels that lie in each
/// other where they come out, one a few metres before the other (a fork). The
/// longer one's side is open there, as far as the shorter one's road is
/// free: that is the way out, no gap. Only the pieces of the road that do lie
/// in the other tunnel, no wider and no higher than the road's clear profile:
/// everywhere else, and beside and over it, an open side is a gap.
fn shared_openings<'a>(
    m: &Mouth,
    tunnels: impl Iterator<Item = (&'a PackageTunnel, u32, ocw_world::graph::RoadClass)>,
    inside: &dyn Fn(u32, Vec3) -> bool,
) -> crate::tunnel_clear::Cutter {
    let Some(x) = m.road.first() else {
        return Default::default();
    };
    let mut rooms = Vec::new();
    for (t, i, class) in tunnels {
        for o in t.mouths.iter().filter(|o| roofed(o.kind)) {
            let near = |y: &ocw_world::tunnels::AxisSample| {
                (y.p[0] - x.p[0]).hypot(y.p[1] - x.p[1]) < 2.0 * SHARED_M
            };
            let Some(y) = o.road.first().filter(|y| near(y)) else {
                continue;
            };
            // (The mouth's own road is a few metres long.)
            let mut on: Vec<_> = (t.samples.iter())
                .filter(|q| (0.0..=SHARED_M).contains(&((q.s - o.s) * o.out)))
                .collect();
            on.sort_by(|a, b| ((a.s - b.s) * o.out).total_cmp(&0.0));
            let road: Vec<_> = match on.len() > o.road.len() / 2 {
                true => std::iter::once(y).chain(on).collect(),
                false => o.road.iter().collect(),
            };
            for w in road.windows(2) {
                let at = |k: f64, l: f64| {
                    let [a, b] = [w[0], w[1]].map(|q| (q.at(l), q.road_y));
                    let mix = |a: f64, b: f64| (a + (b - a) * k) as f32;
                    Vec3::new(
                        mix(a.0[0], b.0[0]),
                        mix(a.1, b.1) + EYE_UP_M as f32,
                        mix(a.0[1], b.0[1]),
                    )
                };
                let l = t.width / 2.0;
                let looked =
                    [0.0, 0.5, 1.0].map(|k| [-l, -l / 2.0, 0.0, l / 2.0, l].map(|l| at(k, l)));
                if looked.into_iter().flatten().any(|p| inside(i, p)) {
                    let piece = [w[0], w[1]].map(|q| (q.p, q.road_y));
                    rooms.extend(crate::tunnel_clear::opening(&piece, t.width, class));
                }
            }
        }
    }
    crate::tunnel_clear::Cutter::new(&rooms, 0.0)
}

/// The tunnels of a package as both apps draw them, by edge.
struct Tunnels {
    next: BTreeMap<u32, [Option<Next>; 2]>,
    drawn: HashMap<u32, (PackageTunnel, Vec<Volume>)>,
}

fn around(k: TileKey) -> impl Iterator<Item = TileKey> {
    (-1..=1).flat_map(move |dx| {
        (-1..=1).map(move |dz| TileKey {
            x: k.x + dx,
            z: k.z + dz,
        })
    })
}

/// Casts the rays at every portal of `pkg` (all tiles, or `tiles`): a
/// finding ([`GAP`]) per portal with a gap, and how many portals there are.
pub fn measure_portals(
    pkg: &WorldPackage,
    tiles: Option<&BTreeSet<TileKey>>,
) -> (RuleReport, usize) {
    let Some((sweep, count)) = portal_sweep(pkg, tiles) else {
        return Default::default();
    };
    let r = crate::road_rules::measure_each(pkg, &[sweep]).pop();
    (r.unwrap_or_default(), count)
}

/// [`measure_portals`] as one of several sweeps, and how many portals there
/// are; none without any.
pub(crate) fn portal_sweep<'a>(
    pkg: &'a WorldPackage,
    tiles: Option<&BTreeSet<TileKey>>,
) -> Option<(crate::road_rules::Sweep<'a>, usize)> {
    let g = (pkg.graph.as_deref()).filter(|_| pkg.look.tunnels.is_some())?;
    let size = f64::from(pkg.tile_size_m);
    let ways: Vec<u32> = (0..g.edges.len() as u32)
        .filter(|&i| g.edges[i as usize].tunnel && g.edges[i as usize].points.len() >= 2)
        .collect();
    let mut all = Tunnels {
        next: ocw_world::tunnels::mouth::goes_on(g, &ways),
        drawn: HashMap::new(),
    };
    let mut portals: BTreeMap<TileKey, Vec<(u32, usize)>> = BTreeMap::new();
    let nearby = crate::tunnel_clear::Nearby::new(pkg, g, &all.next);
    for (&i, &next) in &all.next {
        let Some(t) = PackageTunnel::beside(pkg, g, &nearby, i, next) else {
            continue;
        };
        for (k, m) in t.mouths.iter().enumerate().filter(|(_, m)| roofed(m.kind)) {
            let Some(x) = m.road.first() else { continue };
            let key = TileKey::containing(x.p, size);
            if tiles.is_none_or(|t| t.contains(&key)) && pkg.tiles.contains_key(&key) {
                portals.entry(key).or_default().push((i, k));
            }
        }
        let v = ocw_world::tunnels::space::volumes(
            &g.edges[i as usize],
            i,
            Some(&t.sections),
            &t.mouths,
        );
        all.drawn.insert(i, (t, v));
    }
    let count = portals.values().map(Vec::len).sum();
    let keys: BTreeSet<TileKey> = portals.keys().copied().collect();
    if keys.is_empty() {
        return None;
    }
    let ground = move |x: f64, z: f64| pkg.surface_height(x, z);
    let pj = crate::junction_mesh::PackageJunctions::new(pkg);
    let mut earths: HashMap<u32, crate::portal_earth::Earth> = HashMap::new();
    for &(i, _) in portals.values().flatten() {
        let (t, _) = &all.drawn[&i];
        earths
            .entry(i)
            .or_insert_with(|| crate::portal_earth::earth(pkg, pj.as_ref(), i, t));
    }
    let crossings = ocw_world::tunnels::crossed::Crossings::new(g, None);
    let sweep = crate::road_rules::Sweep::new(Some(&keys), move |c, pj, out| {
        // The openings under other roads near the tile.
        let openings: Vec<_> = pj
            .map(|pj| {
                around(c.key)
                    .filter_map(|k| crate::passages::TilePassages::of_tile(pkg, pj, k))
                    .flat_map(|t| crate::passages::cuts(&t, &ground))
                    .collect()
            })
            .unwrap_or_default();
        for &(i, k) in portals.get(&c.key).into_iter().flatten() {
            let (t, _) = &all.drawn[&i];
            let m = &t.mouths[k];
            let at = m.road[0].p;
            let close = |t: &PackageTunnel| {
                t.samples
                    .iter()
                    .any(|x| (x.p[0] - at[0]).hypot(x.p[1] - at[1]) < NEAR_M)
            };
            let mut near: Vec<_> = all.drawn.iter().filter(|(_, (t, _))| close(t)).collect();
            near.sort_by_key(|(i, _)| **i);
            let mid = Vec2::new(at[0] as f32, at[1] as f32);
            let r = NEAR_M as f32;
            let mut tris: Vec<[Vec3; 3]> = Vec::new();
            // What stands in front of the portals, and other tunnels' tubes.
            let mut structure: Vec<(u32, Vec<[Vec3; 3]>)> = Vec::new();
            let mut tubes = structure.clone();
            for (j, (t, _)) in &near {
                let mut m = t.meshes(0);
                if let Some(e) = earths.get(j) {
                    m.tube.append(e.face.clone());
                }
                for part in [&m.tube, &m.lit] {
                    let from = tris.len();
                    tris.extend(part.indices.as_chunks::<3>().0.iter().filter_map(|x| {
                        let v = x.map(|i| Vec3::from(part.positions[i as usize]));
                        v.iter().any(|v| v.xz().distance(mid) < r).then_some(v)
                    }));
                    if std::ptr::eq(part, &m.tube) {
                        let (front, tube) = tris[from..]
                            .iter()
                            .copied()
                            .partition(|v| **j == i || in_front(&t.mouths, v));
                        structure.push((**j, front));
                        tubes.push((**j, tube));
                    }
                }
            }
            // (With the tunnels' own open stretches.)
            let mut surface: Vec<[Vec3; 3]> = Vec::new();
            c.near.tris_in(mid - r, mid + r, |t| {
                tris.push(t.v);
                if t.kind == crate::road_mesh::Kind::Surface as u8 {
                    surface.push(t.v);
                }
            });
            let e = &g.edges[i as usize];
            let [before, bare] = crate::portal_earth::bare_m2(pkg, t, m, &earths[&i]);
            if before.max(bare) >= BARE_LEAST_M2 {
                let x = &m.road[0];
                out.push(RuleFinding {
                    key: BARE,
                    at: [x.p[0], x.road_y, x.p[1]],
                    value: bare as f32,
                    samples: before.round() as usize,
                    tile: c.key,
                    who: Who::Edge(i),
                    other: None,
                    note: format!(
                        "the portal at {:.1} m of way {}: {bare:.0} m² of the tube in the open behind it ({before:.0} m² over the terrain alone)",
                        m.s, e.osm_way
                    ),
                });
            }
            // (Each at its nearest mouth.)
            let nearest = |p: [f64; 3]| {
                let far = |m: &Mouth| {
                    let q = m.road[0].p;
                    (q[0] - p[0]).hypot(q[1] - p[2])
                };
                (0..t.mouths.len())
                    .filter(|&o| roofed(t.mouths[o].kind) && !t.mouths[o].road.is_empty())
                    .min_by(|&a, &b| far(&t.mouths[a]).total_cmp(&far(&t.mouths[b])))
            };
            for b in ocw_world::tunnels::crossed::bare(&t.samples, &t.sections, &crossings) {
                if nearest(b.at) != Some(k) {
                    continue;
                }
                out.push(RuleFinding {
                    key: CROSSED,
                    at: b.at,
                    value: b.by_m as f32,
                    samples: 1,
                    tile: c.key,
                    who: Who::Edge(i),
                    other: Some(Who::Edge(b.under)),
                    note: format!(
                        "the roof of way {} stands up to {:.1} m out of the ground from {:.0} to {:.0} m, under way {}",
                        e.osm_way, b.by_m, b.from, b.to, g.edges[b.under as usize].osm_way,
                    ),
                });
            }
            let mut rims = crate::portal_earth::rims(pkg, t, &earths[&i]);
            rims.retain(|r| nearest(r.0) == Some(k));
            if let Some(&(at, over)) = rims.first() {
                out.push(RuleFinding {
                    key: RIM,
                    at,
                    value: over as f32,
                    samples: rims.len(),
                    tile: c.key,
                    who: Who::Edge(i),
                    other: None,
                    note: format!(
                        "the portal at {:.1} m of way {}: the earth over it ends {over:.1} m over the ground ({} places)",
                        m.s,
                        e.osm_way,
                        rims.len()
                    ),
                });
            }
            for (key, parts) in [(ON_ROAD, &structure), (TUBES, &tubes)] {
                let (n, Some((p, by, whose))) =
                    over_the_road(m, t.width, drawn_out(t, m), parts, &surface)
                else {
                    continue;
                };
                let other = (whose != i).then(|| g.edges[whose as usize].osm_way);
                out.push(RuleFinding {
                    key,
                    at: [f64::from(p.x), f64::from(p.y), f64::from(p.z)],
                    value: by,
                    samples: n,
                    tile: c.key,
                    who: Who::Edge(i),
                    other: other.map(|_| Who::Edge(whose)),
                    note: format!(
                        "the portal at {:.1} m of way {}: {}{} up to {:.1} cm over the road in front of it ({n} places)",
                        m.s,
                        e.osm_way,
                        if key == TUBES { "the tube" } else { "floor or walls" },
                        other.map_or(String::new(), |o| format!(" of way {o}")),
                        100.0 * by,
                    ),
                });
            }
            let pieces = structure_cut_pieces(
                near.iter()
                    .map(|(_, (t, _))| (&t.samples[..], &t.sections[..], &t.mouths[..])),
                &ground,
                at,
            );
            let halls =
                ocw_world::road_clear::halls(pkg, at.map(|v| v - NEAR_M), at.map(|v| v + NEAR_M));
            let mut scene = Scene {
                tris,
                cut: TunnelCut::new(&crate::tunnel_cut::nearest_pieces(
                    pieces.into_iter().chain(openings.iter().copied()),
                    at,
                )),
                volumes: near
                    .iter()
                    .flat_map(|(_, (_, v))| v.iter().copied())
                    .chain(halls.iter().flat_map(|h| h.volumes()))
                    .filter(closed)
                    .collect(),
                mouths: near
                    .iter()
                    .flat_map(|(i, (t, _))| t.mouths.iter().map(|m| (**i, m.clone())))
                    .collect(),
                shared: Default::default(),
                ground: &ground,
            };
            scene.shared = shared_openings(
                m,
                near.iter()
                    .map(|(j, (t, _))| (t, **j, g.edges[**j as usize].class)),
                &|i, p| scene.in_tube_but(Some(i), p),
            );
            let (gaps, rays) = scene.gaps(t, m);
            let Some(&(_, p, _)) = gaps.first().filter(|_| gaps.len() >= LEAST_RAYS) else {
                continue;
            };
            let e = &g.edges[i as usize];
            let n = |k: Leak| gaps.iter().filter(|x| x.0 == k).count();
            let from: BTreeSet<i64> = gaps.iter().map(|x| (x.2 * 10.0).round() as i64).collect();
            out.push(RuleFinding {
                key: GAP,
                at: [f64::from(p.x), f64::from(p.y), f64::from(p.z)],
                value: 100.0 * gaps.len() as f32 / rays.max(1) as f32,
                samples: gaps.len(),
                tile: c.key,
                who: Who::Edge(i),
                other: None,
                note: format!(
                    "the portal at {:.1} m of way {} ({:?} to {:?}): {} of {} rays leave ({} into the hill, {} out of the tube), seen from {} m in front",
                    m.s,
                    e.osm_way,
                    m.kind,
                    m.beyond,
                    gaps.len(),
                    rays,
                    n(Leak::Ground),
                    n(Leak::Tube),
                    from.iter()
                        .map(|x| format!("{:.1}", *x as f64 / 10.0))
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
            });
        }
    });
    Some((sweep, count))
}

#[cfg(test)]
mod tests;
