//! The general check of the rule *nothing obstructs the road* (decided
//! 2026-12-24, spec 4.8.6; `world-builder walls-check`, I25): the clear
//! profile of every rideable way – not only where another road passes over
//! it ([`crate::passages`]) – swept through everything both apps draw or
//! collide there.
//!
//! **The profile** is taken from the road surfaces as drawn (strips,
//! junction surfaces, places of the tile and its neighbours), so a road the
//! drawing narrows is measured as narrow as it is drawn: from
//! [`FOOT_M`] above the surface up to the way's headroom
//! ([`headroom_m`](ocw_world::passages::headroom_m); a junction surface or
//! a place: a path's), [`WALL_INSIDE_M`](super::WALL_INSIDE_M) inside its
//! edges all round. A point belongs to the highest surface under it; one
//! lying on a road surface itself (an upper road's edge) is that road's,
//! not in the lower one's way (roads lying on each other: 4.8.6 Q1).
//!
//! **What is swept**, one key each ([`KEYS`]): the terrain (less the cuts
//! at portals and openings), the water, the houses, a bridge's structure
//! over its own road, the tunnels' tubes, what stands
//! inside them ([`IN_TUNNEL`]), the street lamps, the posts,
//! pylons and signs, the fences, walls, hedges and guard rails, the ground
//! detail (rocks, shrubs, tufts), the plants' feet, the road dress of the
//! road itself (another road's: `walls.on_road.dress`), what stands in the
//! room a road was narrowed by ([`NARROWED`]) and the parked vehicles.
//! Left out, on purpose: the road barriers OSM maps on the way
//! (gates, bollards; drawn only with `display.road_barriers`), the *Road
//! closed* boards of a live closure (they leave a gap), moving traffic.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use bevy::math::{Vec2, Vec3, Vec3Swizzles};
use ocw_sim::traffic::parked::{CELL_M as PARKED_CELL_M, ParkedCar, ParkedCars};
use ocw_world::graph::{RoadClass, RoadGraph};
use ocw_world::package::TileKey;
use ocw_world::passages::headroom_m;
use ocw_world::{RoadNetwork, WorldPackage};

use super::{
    Ctx, Near, RuleFinding, RuleReport, SPOT_M, STEP_M, Tagged, Tri, WALL_INSIDE_M, Who,
    tri_samples,
};
use crate::junction_mesh::PackageJunctions;
use crate::package::{MeshArrays, TileGround};
use crate::road_mesh::Kind;
use crate::tunnel_cut::{CutPiece, TunnelCut, inside, nearest_pieces, structure_cut_pieces};

pub mod buildings;

pub const TERRAIN: &str = "clear.terrain";
pub const WATER: &str = "clear.water";
pub const BUILDING: &str = "clear.building";
pub const BRIDGE: &str = "clear.bridge";
pub const TUNNEL: &str = "clear.tunnel";
/// The same on the lane of another way than the tunnel's own, those it goes
/// on as and those that meet it at its portal.
pub const TUNNEL_OTHER: &str = "clear.tunnel.other";
/// The road on a tunnel's floor over another way: two carriageways over each
/// other, the class of `road_rules::overlap`.
pub const APART: &str = "road.overlap.apart";
/// Plants, ground detail and objects inside a tunnel's roofed stretches,
/// from wall to wall and portal to portal (the tube is wider and higher
/// than the way's profile, and `plants-check` leaves its road out).
pub const IN_TUNNEL: &str = "clear.in_tunnel";
pub const LAMP: &str = "clear.lamp";
pub const POST: &str = "clear.post";
pub const LINE: &str = "clear.line";
/// The verge's rocks.
pub const DETAIL: &str = "clear.detail";
/// The verge's shrubs, ferns, tufts and stalks. They keep off the roads'
/// lines and junction surfaces like the rocks; where a corner is drawn
/// rounded, wider than its line, a leaf may still hang over it.
pub const VERGE: &str = "clear.verge";
pub const PLANT: &str = "clear.plant";
pub const DRESS: &str = "clear.dress";
/// A wall or verge in the room a road gave up for it
/// ([`ocw_world::junction::ledge`]): beside the road as drawn, but within
/// its width on the map – the profile above, as narrow as the drawing, does
/// not see it.
pub const NARROWED: &str = "clear.narrowed";
pub const VEHICLE: &str = "clear.vehicle";

/// Every class, in the report's order.
pub const KEYS: [&str; 16] = [
    TERRAIN,
    WATER,
    BUILDING,
    BRIDGE,
    TUNNEL,
    TUNNEL_OTHER,
    IN_TUNNEL,
    LAMP,
    POST,
    LINE,
    DETAIL,
    VERGE,
    PLANT,
    DRESS,
    NARROWED,
    VEHICLE,
];

/// The profile starts this far above the drawn surface (m; as the
/// passages': lower is a verge's or a joint's step).
pub const FOOT_M: f32 = 0.15;
/// Ground and water cover a road from this far above it (m): they are
/// drawn instead of it, however little higher they lie – unlike a wall's
/// foot or a joint's step ([`FOOT_M`]).
pub const COVER_M: f32 = 0.02;
/// … and count this far inside its edges (m; a wall's thickness has no
/// part in it, so nearer than [`WALL_INSIDE_M`](super::WALL_INSIDE_M)).
pub const COVER_INSIDE_M: f32 = 0.1;
/// A point this near over a road surface, or under it, lies on that road
/// (m).
const ON_M: f32 = 0.3;
/// The dress of the road going on higher than this over it hangs from
/// another road (m; the passages' check).
const DRESS_MAX_UP_M: f32 = 2.2;
/// The tunnels' roads are cut this fine along (m).
const TUNNEL_STEP_M: f64 = 2.0;
/// A square or joint this near a tunnel's end is where its road goes on (m).
const AT_END_M: f64 = 15.0;
/// The rooms of the ways beside a tunnel go by pieces of such a length (m),
/// and a road's edge lies beside its line.
const PIECE_M: f64 = ocw_world::graph::PROFILE_STEP_M + 3.0;
/// A line obstacle's mesh reaches this far from its line (m).
const LINE_REACH_M: f32 = 0.6;

/// A road narrowed by less than this is drawn whole (m).
const GIVEN_MIN_M: f64 = 0.05;
/// What lies this little under a road's surface is flush with it (m).
const FLUSH_M: f32 = 0.05;

/// One thing in a way's profile.
struct Hit {
    at: Vec3,
    up: f32,
    on: Who,
}

/// A tile's surfaces with the headroom of the ways on them.
struct Profile<'a> {
    near: &'a Near<'a>,
    graph: Option<&'a RoadGraph>,
    /// The road surfaces alone per grid cell: what lies off every road, or
    /// far over it, is left out by one look.
    ways: HashMap<(i32, i32), Ways<'a>>,
}

/// The road surfaces of a grid cell with their lowest and highest point.
struct Ways<'a> {
    lo: f32,
    hi: f32,
    tris: Vec<&'a Tri>,
}

/// The highest headroom of a way (m).
const MAX_HEADROOM_M: f32 = 4.5;

impl<'a> Profile<'a> {
    fn new(near: &'a Near<'a>, graph: Option<&'a RoadGraph>) -> Self {
        let mut ways: HashMap<(i32, i32), Ways<'a>> = HashMap::new();
        for t in near.0.iter().flat_map(|t| t.of_kind(Kind::Surface)) {
            let (lo, hi) = (
                t.v[0].min(t.v[1]).min(t.v[2]),
                t.v[0].max(t.v[1]).max(t.v[2]),
            );
            for x in super::cell(lo.x)..=super::cell(hi.x) {
                for z in super::cell(lo.z)..=super::cell(hi.z) {
                    let w = ways.entry((x, z)).or_insert(Ways {
                        lo: f32::MAX,
                        hi: f32::MIN,
                        tris: Vec::new(),
                    });
                    (w.lo, w.hi) = (w.lo.min(lo.y), w.hi.max(hi.y));
                    w.tris.push(t);
                }
            }
        }
        Self { near, graph, ways }
    }

    /// Whether something from `lo` to `hi` (heights) in cell `c` can be in
    /// a way's profile.
    fn may(&self, c: (i32, i32), lo: f32, hi: f32) -> bool {
        self.ways
            .get(&c)
            .is_some_and(|w| hi >= w.lo && lo <= w.hi + MAX_HEADROOM_M)
    }

    /// Every road surface over `p`: `f(triangle, its height there)`.
    fn each_at(&self, p: Vec2, mut f: impl FnMut(&Tri, f32)) {
        let Some(w) = self.ways.get(&(super::cell(p.x), super::cell(p.y))) else {
            return;
        };
        for t in &w.tris {
            if let Some((h, true)) = super::tri_at(&t.v, p) {
                f(t, h);
            }
        }
    }

    /// Whether a road surface lies within about `r` of `p`.
    fn beside(&self, p: Vec2, r: f32) -> bool {
        let mut on = false;
        (0..=8).any(|i| {
            let a = i as f32 * std::f32::consts::FRAC_PI_4;
            let d = if i == 8 { 0.0 } else { r };
            self.each_at(p + Vec2::from_angle(a) * d, |_, _| on = true);
            on
        })
    }

    fn headroom(&self, on: Who) -> f32 {
        on.edge()
            .and_then(|e| self.graph?.edges.get(e))
            .map_or(headroom_m(RoadClass::Path), |e| headroom_m(e.class)) as f32
    }

    /// Whether `p` lies `inside` metres inside the surface at height `h`.
    fn within(&self, p: Vec2, h: f32, inside: f32) -> bool {
        [Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y].into_iter().all(|d| {
            let mut on = false;
            self.each_at(p + d * inside, |_, h2| {
                on |= (h2 - h).abs() < 0.5;
            });
            on
        })
    }

    /// The way whose clear profile `q` stands in, from `foot` above its
    /// surface: (the surface, how high above it).
    fn holds(&self, q: Vec3, foot: f32) -> Option<(Who, f32)> {
        let mut best: Option<(Who, f32)> = None;
        let mut on_a_road = false;
        self.each_at(q.xz(), |r, h| {
            let up = q.y - h;
            if up >= foot {
                if best.is_none_or(|b| up < b.1) {
                    best = Some((r.who, up));
                }
            } else if up > -ON_M {
                on_a_road = true;
            }
        });
        let (on, up) = best.filter(|_| !on_a_road)?;
        // What covers a road counts nearer to its edge than what stands on it.
        let inside = if foot < FOOT_M {
            COVER_INSIDE_M
        } else {
            WALL_INSIDE_M
        };
        (up <= self.headroom(on) && self.within(q.xz(), q.y - up, inside)).then_some((on, up))
    }

    /// Whether a triangle's box can be in a way's profile.
    fn any_in(&self, lo: Vec3, hi: Vec3) -> bool {
        (super::cell(lo.x)..=super::cell(hi.x))
            .any(|x| (super::cell(lo.z)..=super::cell(hi.z)).any(|z| self.may((x, z), lo.y, hi.y)))
    }

    /// The points of a triangle in a profile, once per grid cell (`seen`).
    fn tri(
        &self,
        t: &[Vec3; 3],
        foot: f32,
        seen: &mut HashSet<(i32, i32)>,
        keep: &dyn Fn(Vec3, Who) -> bool,
        out: &mut Vec<Hit>,
    ) {
        let (lo, hi) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
        if !self.any_in(lo, hi) {
            return;
        }
        tri_samples(t, |p, y| {
            if !self.may((super::cell(p.x), super::cell(p.y)), y, y) {
                return;
            }
            let g = ((p.x / STEP_M).round() as i32, (p.y / STEP_M).round() as i32);
            if seen.contains(&g) {
                return;
            }
            let q = Vec3::new(p.x, y, p.y);
            if let Some((on, up)) = self.holds(q, foot)
                && keep(q, on)
            {
                seen.insert(g);
                out.push(Hit { at: q, up, on });
            }
        });
    }

    /// Every triangle of `m`, placed at `origin`.
    fn mesh(&self, m: &MeshArrays, origin: Vec3, foot: f32, out: &mut Vec<Hit>) {
        let mut seen = HashSet::new();
        for t in m.indices.as_chunks::<3>().0 {
            let v = t.map(|i| Vec3::from(m.positions[i as usize]) + origin);
            self.tri(&v, foot, &mut seen, &|_, _| true, out);
        }
    }
}

/// The hits as places: chained within [`SPOT_M`], the largest first.
fn places(hits: Vec<Hit>) -> Vec<Vec<Hit>> {
    let g = |v: f32| (v / SPOT_M).floor() as i32;
    let mut cells: BTreeMap<(i32, i32), Vec<Hit>> = BTreeMap::new();
    for h in hits {
        cells.entry((g(h.at.x), g(h.at.z))).or_default().push(h);
    }
    // Neighbouring cells are one place.
    let mut out: Vec<Vec<Hit>> = Vec::new();
    while let Some((&first, _)) = cells.first_key_value() {
        let (mut open, mut place) = (vec![first], Vec::new());
        while let Some(c) = open.pop() {
            let Some(l) = cells.remove(&c) else { continue };
            place.extend(l);
            open.extend((-1..=1).flat_map(|x| (-1..=1).map(move |z| (c.0 + x, c.1 + z))));
        }
        out.push(place);
    }
    out.sort_by_key(|p| std::cmp::Reverse(p.len()));
    out
}

/// The places of `hits` as findings of `key`; `what` names a hit's thing.
fn report(
    key: &'static str,
    tile: TileKey,
    hits: Vec<Hit>,
    what: &dyn Fn(&Hit) -> String,
    out: &mut Vec<RuleFinding>,
) {
    for p in places(hits) {
        let Some(low) = p.iter().min_by(|a, b| a.up.total_cmp(&b.up)) else {
            continue;
        };
        let area = p.len() as f32 * STEP_M * STEP_M;
        out.push(RuleFinding {
            key,
            at: low.at.to_array().map(f64::from),
            value: area,
            samples: p.len(),
            tile,
            who: Who::Joint,
            other: Some(low.on),
            note: format!(
                "{} from {:.2} m above the road, over {area:.2} m² of it",
                what(low),
                low.up
            ),
        });
    }
}

/// Whether a tunnel's part `h` stands on its own way (the first of `mine`);
/// on another of `mine`, those it goes on as or that meet it at an end, as
/// far as the renderer takes them for its own road
/// ([`crate::tunnel_clear::TURNS_M`]); or on a square or joint at one of the
/// ends of its line `points`.
fn of_its_own(mine: &[u32], points: &[[f64; 2]], h: &Hit) -> bool {
    let within = |m: f64| {
        let off = |q: &[f64; 2]| (q[0] - f64::from(h.at.x)).hypot(q[1] - f64::from(h.at.z));
        points.first().is_some_and(|q| off(q) < m) || points.last().is_some_and(|q| off(q) < m)
    };
    match h.on {
        Who::Edge(e) if mine.first() == Some(&e) => true,
        Who::Edge(e) => mine.contains(&e) && within(crate::tunnel_clear::TURNS_M + PIECE_M),
        _ => within(AT_END_M),
    }
}

/// The terrain's cuts near a tile (its tunnels' portals, the openings
/// under roads), as the shader takes them: the pieces nearest the place.
pub(super) struct Cuts<'a> {
    pkg: &'a WorldPackage,
    tunnels: Vec<crate::tunnel::PackageTunnel>,
    openings: Vec<CutPiece>,
    at: HashMap<(i32, i32), TunnelCut>,
}

impl<'a> Cuts<'a> {
    /// The cuts of the tunnels among `edges` only.
    pub(super) fn of_tunnels(pkg: &'a WorldPackage, edges: &[u32]) -> Self {
        Self {
            pkg,
            tunnels: crate::passages::tunnel_structures(pkg, None, edges).1,
            openings: Vec::new(),
            at: HashMap::new(),
        }
    }

    pub(super) fn cuts(&mut self, q: Vec3) -> bool {
        if self.tunnels.is_empty() && self.openings.is_empty() {
            return false;
        }
        let c = ((q.x / 10.0).floor() as i32, (q.z / 10.0).floor() as i32);
        let (pkg, tunnels, openings) = (self.pkg, &self.tunnels, &self.openings);
        let cut = self.at.entry(c).or_insert_with(|| {
            let mid = [f64::from(c.0) * 10.0 + 5.0, f64::from(c.1) * 10.0 + 5.0];
            let tunnels = structure_cut_pieces(
                tunnels
                    .iter()
                    .map(|t| (&t.samples[..], &t.sections[..], &t.mouths[..])),
                &|x, z| pkg.surface_height(x, z),
                mid,
            );
            TunnelCut::new(&nearest_pieces(
                tunnels.into_iter().chain(openings.iter().copied()),
                mid,
            ))
        });
        inside(q, cut)
    }
}

/// The road surfaces of the tunnels among `edges`: no strip of a tile (the
/// tubes' meshes draw them), so made here from the graph.
pub(super) fn tunnel_roads(g: &RoadGraph, edges: &[u32]) -> Tagged {
    let mut out = Tagged::default();
    for &ei in edges {
        let e = &g.edges[ei as usize];
        if !e.tunnel || e.points.len() < 2 || e.profile.is_empty() {
            continue;
        }
        let e = &*ocw_world::tunnels::unhooked(e);
        let len = e.length_m();
        let n = (len / TUNNEL_STEP_M).ceil().max(1.0) as usize;
        let row = |k: usize| {
            let s = len * k as f64 / n as f64;
            let (p, d) = ocw_world::tunnels::point_dir(&e.points, s);
            let y = e.height_at(s).unwrap_or(0.0) as f32 + crate::ROAD_SURFACE_LIFT_M;
            [-e.width_m / 2.0, e.width_m / 2.0]
                .map(|l| Vec3::new((p[0] - d[1] * l) as f32, y, (p[1] + d[0] * l) as f32))
        };
        for k in 0..n {
            let ([a, b], [c, d]) = (row(k), row(k + 1));
            for v in [[a, b, c], [b, d, c]] {
                // Facing up, as the drawn surfaces.
                let up = (v[1] - v[0]).cross(v[2] - v[0]).y > 0.0;
                out.push(Tri {
                    v: if up { v } else { [v[0], v[2], v[1]] },
                    who: Who::Edge(ei),
                    kind: Kind::Surface as u8,
                });
            }
        }
    }
    out
}

/// Whether a piece is (or, a junction surface, joins) a tunnel.
fn in_tunnel(near: &Near<'_>, g: &RoadGraph, who: Who) -> bool {
    let tunnel = |e: &usize| g.edges.get(*e).is_some_and(|e| e.tunnel);
    match who {
        Who::Edge(e) => tunnel(&(e as usize)),
        Who::Patch(v) => near
            .0
            .iter()
            .any(|t| t.arms.get(&v).is_some_and(|a| a.iter().any(tunnel))),
        _ => false,
    }
}

/// The insides of the tunnels' roofed stretches near a tile.
struct Tubes<'a> {
    /// The edge and its tunnel.
    tubes: Vec<(u32, &'a crate::tunnel::PackageTunnel)>,
    /// The axis pieces (tube, piece) per cell of [`TUBE_CELL_M`].
    cells: HashMap<(i32, i32), Vec<(usize, usize)>>,
    halls: super::drawn::Halls,
}

/// The cells of [`Tubes`] (m).
const TUBE_CELL_M: f64 = 8.0;
/// How far a plant beside a tube is looked for (m).
const TUBE_REACH_M: f64 = 6.0;

impl<'a> Tubes<'a> {
    fn new(
        tubes: Vec<(u32, &'a crate::tunnel::PackageTunnel)>,
        halls: super::drawn::Halls,
    ) -> Self {
        let g = |v: f64| (v / TUBE_CELL_M).floor() as i32;
        let mut cells: HashMap<(i32, i32), Vec<(usize, usize)>> = HashMap::new();
        for (ti, (_, t)) in tubes.iter().enumerate() {
            for (k, w) in t.samples.windows(2).enumerate() {
                let r = w[0].half + TUBE_REACH_M;
                let lo = [0, 1].map(|i| g(w[0].p[i].min(w[1].p[i]) - r));
                let hi = [0, 1].map(|i| g(w[0].p[i].max(w[1].p[i]) + r));
                for x in lo[0]..=hi[0] {
                    for z in lo[1]..=hi[1] {
                        cells.entry((x, z)).or_default().push((ti, k));
                    }
                }
            }
        }
        Self {
            tubes,
            cells,
            halls,
        }
    }

    /// Whether something standing at `foot` (x, y, z) and `height` metres
    /// high reaches into a tube: the tunnel and how high over its road it
    /// begins there. `reach(lo, hi)`: how far it reaches to the side
    /// between these heights over its foot (m).
    fn holds(
        &self,
        foot: [f64; 3],
        height: f64,
        reach: &dyn Fn(f64, f64) -> f64,
    ) -> Option<(Who, f32)> {
        use ocw_world::tunnels::{BOX_ROOF_M, GALLERY_ROOF_M, SectionKind, roof_height};
        let c = [foot[0], foot[2]].map(|v| (v / TUBE_CELL_M).floor() as i32);
        self.cells.get(&(c[0], c[1]))?.iter().find_map(|&(ti, k)| {
            let (ei, tunnel) = &self.tubes[ti];
            let (samples, secs) = (&tunnel.samples, &tunnel.sections);
            let (a, b) = (&samples[k], &samples[k + 1]);
            let d = [b.p[0] - a.p[0], b.p[1] - a.p[1]];
            let len2 = d[0] * d[0] + d[1] * d[1];
            let q = [foot[0] - a.p[0], foot[2] - a.p[1]];
            let t = (q[0] * d[0] + q[1] * d[1]) / len2.max(1e-9);
            if len2 < 1e-9 || !(0.0..=1.0).contains(&t) {
                return None;
            }
            let side = (q[1] * d[0] - q[0] * d[1]).abs() / len2.sqrt();
            let s = a.s + (b.s - a.s) * t;
            let kind = secs.iter().find(|x| x.from <= s && s <= x.to)?.kind;
            let roof = match kind {
                SectionKind::Bored => roof_height(side, a.half),
                SectionKind::Box => BOX_ROOF_M,
                SectionKind::Gallery { .. } => GALLERY_ROOF_M,
                // No roof: a road like any other.
                SectionKind::Open => return None,
            };
            let road = a.road_y + (b.road_y - a.road_y) * t - foot[1];
            let (lo, hi) = (road + f64::from(FOOT_M), road + roof);
            (hi >= 0.0 && lo <= height && side - reach(lo, hi) < a.half)
                .then(|| (Who::Edge(*ei), (lo.max(0.0) - road) as f32))
        })
    }
}

/// The terrain in the profiles of the tile's own surfaces: on a tunnel's
/// road and on what of a square lies in a tube (`tubes`) up to the
/// headroom, on any other however high it lies over it.
fn terrain(
    c: &Ctx<'_>,
    tunnels: &Tagged,
    tubes: &Tubes<'_>,
    p: &Profile<'_>,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
    cuts: &mut Cuts,
) -> Vec<Hit> {
    let mut out = Vec::new();
    let mut seen: HashSet<(i32, i32)> = HashSet::new();
    let Some(g) = p.graph else { return out };
    for t in c.own.index.of_kind(Kind::Surface).chain(&tunnels.tris) {
        let tunnel = in_tunnel(p.near, g, t.who);
        tri_samples(&t.v, |q, y| {
            let cell = ((q.x / STEP_M).round() as i32, (q.y / STEP_M).round() as i32);
            if seen.contains(&cell) || !(c.keep)(Vec3::new(q.x, y, q.y)) {
                return;
            }
            let Some(h) = ground(f64::from(q.x), f64::from(q.y)) else {
                return;
            };
            let (h, up) = (h as f32, h as f32 - y);
            // In a tube the hill lies over the lining.
            let roofed = || {
                let foot = [f64::from(q.x), f64::from(y), f64::from(q.y)];
                tunnel
                    || matches!(tubes.holds(foot, 0.5, &|_, _| 0.0), Some((_, u)) if u < 1.0)
                    || tubes.halls.over(foot).is_some_and(|u| u.abs() < 1.0)
            };
            if up < COVER_M || (up > p.headroom(t.who) && roofed()) {
                return;
            }
            // Under another road's surface it is that road's ground (a
            // square a little under the tunnel's road through it).
            let mut under = false;
            p.each_at(q, |_, h2| {
                under |= h2 > h || (h2 > y + ON_M && h2 > h - 1.0);
            });
            let at = Vec3::new(q.x, h, q.y);
            if under || !p.within(q, y, COVER_INSIDE_M) || cuts.cuts(at) {
                return;
            }
            seen.insert(cell);
            out.push(Hit { at, up, on: t.who });
        });
    }
    out
}

/// The road's own dress – verges, walls, kerbs, sidewalks – on its own
/// surface or that of the road it goes on as (a hairpin's legs, a joint):
/// what [`super::walls`] leaves out.
fn dress(c: &Ctx<'_>, p: &Profile<'_>) -> Vec<Hit> {
    let mut out = Vec::new();
    // The road's very own over it: a hairpin's upper leg hangs its bank
    // over the lower one at any height, and no passage looks there.
    for same in [true, false] {
        let mut hits = Vec::new();
        let mut seen = HashSet::new();
        for t in &c.own.index.tris {
            if t.kind == Kind::Surface as u8 || t.kind == Kind::Crossing as u8 {
                continue;
            }
            p.tri(
                &t.v,
                FOOT_M,
                &mut seen,
                &|q, on| (c.keep)(q) && (on == t.who) == same && !c.foreign(t.who, on, q.xz(), 8.0),
                &mut hits,
            );
        }
        hits.retain(|h| same || h.up < DRESS_MAX_UP_M);
        out.extend(hits);
    }
    out
}

/// The strips the roads among `edges` were narrowed by for a wall beside
/// them: from the drawn edge to the mapped one, at the road's height.
fn given_room(g: &RoadGraph, pj: &PackageJunctions, edges: &[u32]) -> Tagged {
    let mut out = Tagged::default();
    for &ei in edges {
        let e = &g.edges[ei as usize];
        let len = e.length_m();
        if e.tunnel || len <= 0.0 || pj.set.ledge(g, ei as usize).is_none() {
            continue;
        }
        let half = e.width_m / 2.0;
        let n = len.ceil().max(1.0) as usize;
        // The drawn and the mapped edge, [left, right].
        let row = |k: usize| {
            let s = len * k as f64 / n as f64;
            let (p, d) = ocw_world::tunnels::point_dir(&e.points, s);
            let y = pj
                .set
                .drawn_height(g, ei as usize, s, p)
                .or_else(|| e.height_at(s))
                .unwrap_or(0.0) as f32
                + crate::ROAD_SURFACE_LIFT_M;
            let at = |l: f64| Vec3::new((p[0] - d[1] * l) as f32, y, (p[1] + d[0] * l) as f32);
            let [l, r] = pj.set.edge_span(g, ei as usize, s);
            [
                [(l, at(-l)), (half, at(-half))],
                [(r, at(r)), (half, at(half))],
            ]
        };
        let mut a = row(0);
        for k in 1..=n {
            let b = row(k);
            for side in 0..2 {
                let ([p, q], [r, t]) = (a[side], b[side]);
                if (q.0 - p.0).max(t.0 - r.0) < GIVEN_MIN_M {
                    continue;
                }
                for v in [[p.1, q.1, r.1], [q.1, t.1, r.1]] {
                    let up = (v[1] - v[0]).cross(v[2] - v[0]).y > 0.0;
                    out.push(Tri {
                        v: if up { v } else { [v[0], v[2], v[1]] },
                        who: Who::Edge(ei),
                        kind: Kind::Surface as u8,
                    });
                }
            }
            a = b;
        }
    }
    out
}

/// The road dress – a wall, its top, a verge – standing in that room: up to
/// the way's headroom over it, or flush with it (a wall's top between two
/// strips of asphalt); where a road surface is drawn after all, the other
/// classes look.
fn narrowed(c: &Ctx<'_>, p: &Profile<'_>, room: &Tagged) -> Vec<Hit> {
    let mut out = Vec::new();
    if room.is_empty() {
        return out;
    }
    let mut seen: HashSet<(i32, i32)> = HashSet::new();
    for t in &c.own.index.tris {
        if t.kind == Kind::Surface as u8 || t.kind == Kind::Crossing as u8 {
            continue;
        }
        tri_samples(&t.v, |q, y| {
            let g = ((q.x / STEP_M).round() as i32, (q.y / STEP_M).round() as i32);
            let at = Vec3::new(q.x, y, q.y);
            if seen.contains(&g) || !(c.keep)(at) {
                return;
            }
            let mut on: Option<(Who, f32)> = None;
            room.each_at(q, |r, h| {
                let up = y - h;
                if (-FLUSH_M..=p.headroom(r.who)).contains(&up) && on.is_none_or(|o| up < o.1) {
                    on = Some((r.who, up));
                }
            });
            let Some((on, up)) = on else { return };
            let mut road = false;
            p.each_at(q, |_, _| road = true);
            if !road {
                seen.insert(g);
                out.push(Hit { at, up, on });
            }
        });
    }
    out
}

/// The parked cars of a world, for the sweep.
pub fn parked_cars(pkg: &WorldPackage) -> Option<ParkedCars> {
    let graph = pkg.graph.clone()?;
    ParkedCars::new(Arc::new(
        RoadNetwork::new(graph)
            .with_package_junctions(pkg)
            .with_obstacles(ocw_world::obstacles::WorldObstacles::from_package(pkg).map(Arc::new))
            .with_ground(Some(Arc::new(ocw_world::ground::GroundMap::from_package(
                pkg,
            ))))
            .with_traffic_of(pkg),
    ))
}

/// A parked car's body over the surfaces, sampled in plan.
fn vehicle(p: &Profile<'_>, car: &ParkedCar, out: &mut Vec<Hit>) {
    let [hl, hw] = car.half;
    let (nl, nw) = ((8.0 * hl).ceil() as i32, (8.0 * hw).ceil() as i32);
    for i in 0..=nl {
        for k in 0..=nw {
            let l = hl * (2.0 * f64::from(i) / f64::from(nl) - 1.0);
            let w = hw * (2.0 * f64::from(k) / f64::from(nw) - 1.0);
            let q = Vec3::new(
                (car.pos[0] + car.heading[0] * l - car.heading[1] * w) as f32,
                car.pos[1] as f32 + 0.6,
                (car.pos[2] + car.heading[1] * l + car.heading[0] * w) as f32,
            );
            if let Some((on, up)) = p.holds(q, FOOT_M) {
                out.push(Hit { at: q, up, on });
            }
        }
    }
}

/// The parked cars of tile `key` over the surfaces.
fn vehicles(p: &Profile<'_>, parked: &ParkedCars, key: TileKey, size: f64) -> Vec<Hit> {
    let per = (size / PARKED_CELL_M).round() as i32;
    let mut out = Vec::new();
    for cell in (0..per).flat_map(|x| (0..per).map(move |z| (key.x * per + x, key.z * per + z))) {
        for car in parked.cell(cell).iter() {
            vehicle(p, car, &mut out);
        }
    }
    out
}

/// Sweeps the clear profile of every rideable way of a tile through
/// everything drawn and collided there.
pub(crate) fn clear(
    pkg: &WorldPackage,
    c: &Ctx<'_>,
    pj: Option<&PackageJunctions>,
    parked: Option<&ParkedCars>,
    out: &mut Vec<RuleFinding>,
) {
    let (key, size) = (c.key, f64::from(pkg.tile_size_m));
    let edges = pj.map_or(&[][..], |pj| pj.passages.edges(key));
    let roads = pkg
        .graph
        .as_deref()
        .map_or_else(Tagged::default, |g| tunnel_roads(g, edges));
    let mut near = Near(c.near.0.clone());
    near.0.push(&roads);
    let p = Profile::new(&near, pkg.graph.as_deref());
    let Some(m) = crate::package::build_tile_for_clearance(pkg, key, pj) else {
        return;
    };
    let ground = TileGround::new(pkg, key, Some(&m.terrain));
    let plain = |s: &'static str| move |_: &Hit| s.to_string();

    // The tunnels' meshes and the terrain's cuts.
    let (tubes, structures) = crate::passages::tunnel_structures(pkg, pj, edges);
    let height = |x: f64, z: f64| pkg.surface_height(x, z);
    let mut openings: Vec<CutPiece> = Vec::new();
    if let Some(pj) = pj {
        for k in super::around(key) {
            if let Some(t) = crate::passages::TilePassages::of_tile(pkg, pj, k) {
                openings.extend(crate::passages::cuts(&t, &height));
            }
        }
    }
    let bodies = structures.clone();
    let tunnels = tubes.iter().map(|(ei, _)| *ei).zip(&bodies);
    let drawn_ground = drawn_ground(pkg, pj, &ground, tunnels);
    let o = key.origin(size);
    let halls = match bodies.is_empty() {
        true => Default::default(),
        false => super::drawn::Halls::within(pkg, o, o.map(|v| v + size)),
    };
    let inside_of = Tubes::new(
        tubes.iter().map(|(ei, _)| *ei).zip(&bodies).collect(),
        halls,
    );
    let mut cuts = Cuts {
        pkg,
        tunnels: structures,
        openings,
        at: HashMap::new(),
    };
    report(
        TERRAIN,
        key,
        terrain(c, &roads, &inside_of, &p, &drawn_ground, &mut cuts),
        &plain("terrain"),
        out,
    );

    // The areas (lakes, rivers, the sea) and the streams' ribbons.
    for (ribbon, what) in [(false, "water"), (true, "a stream")] {
        let part = MeshArrays {
            positions: m.water.positions.clone(),
            indices: (m.water.indices.as_chunks::<3>().0.iter())
                .filter(|t| (m.water.uvs[t[0] as usize][1] == crate::water::KIND_RIVER) == ribbon)
                .flatten()
                .copied()
                .collect(),
            ..Default::default()
        };
        let mut hits = Vec::new();
        p.mesh(&part, Vec3::ZERO, COVER_M, &mut hits);
        // Under the ground no water shows.
        hits.retain(|h| {
            ground
                .height(f64::from(h.at.x), f64::from(h.at.z))
                .is_none_or(|g| g < f64::from(h.at.y))
        });
        report(WATER, key, hits, &plain(what), out);
    }

    let mut hits = Vec::new();
    for part in &m.houses.near {
        p.mesh(&part.mesh, Vec3::from(part.origin), FOOT_M, &mut hits);
    }
    report(BUILDING, key, hits, &plain("building"), out);

    // A bridge's structure over the road it carries (over the ways under it:
    // the passages; over other roads on it: `bridge_clip`).
    if let (Some(g), Some(pj)) = (p.graph, pj) {
        let own = crate::bridges::own_bridges(pkg, key, None);
        let strips = crate::bridges::strips_around(pkg, key);
        let surfaces = if own.is_empty() {
            Default::default()
        } else {
            crate::bridges::deck_surfaces(g, pj, key, &strips, &own)
        };
        for b in own {
            let drawn = crate::bridges::drawn_bridge(
                pkg,
                Some(pj),
                b,
                &surfaces,
                &crate::bridges::own_strips(b, &strips),
            );
            let mut seen = HashSet::new();
            let mut hits = Vec::new();
            for o in crate::passages::bridge_parts(drawn.as_ref().unwrap_or(b), Who::Joint) {
                let own = |_: Vec3, on: Who| {
                    on.edge()
                        .and_then(|e| g.edges.get(e))
                        .is_some_and(|e| e.id == b.edge)
                };
                p.tri(&o.tri, FOOT_M, &mut seen, &own, &mut hits);
            }
            report(BRIDGE, key, hits, &plain("the bridge's structure"), out);
        }
    }

    // Its walls, vault and frames, and the floor beside its road; the road
    // on its floor is a carriageway over another one.
    let (mut hits, mut apart) = (Vec::new(), Vec::new());
    let (mut seen, mut seen_road) = (HashSet::new(), HashSet::new());
    let ways = pkg.graph.as_deref().map(|g| {
        let all: Vec<u32> = tubes.iter().map(|x| x.0).collect();
        (g, ocw_world::tunnels::mouth::goes_on(g, &all))
    });
    for ((ei, tube), t) in tubes.iter().zip(&bodies) {
        let own = t.carriageway();
        let mut here = Vec::new();
        for t in tube.indices.as_chunks::<3>().0 {
            let t = t.map(|i| Vec3::from(tube.positions[i as usize]));
            let floor = own.is_floor(t.map(|v| v.as_dvec3()));
            // (Its road, with the closed edge where the floor is cut.)
            let road = |q: Vec3| {
                let q = q.as_dvec3();
                floor && own.is_road(q) || own.is_slab(q)
            };
            let wall = |q: Vec3, _| (c.keep)(q) && !road(q);
            p.tri(&t, FOOT_M, &mut seen, &wall, &mut here);
            let on = |q: Vec3, _| (c.keep)(q) && road(q);
            p.tri(&t, FOOT_M, &mut seen_road, &on, &mut apart);
        }
        if let Some((g, next)) = ways.as_ref().filter(|_| !here.is_empty()) {
            let mut mine: Vec<u32> = vec![*ei];
            mine.extend(
                crate::tunnel_clear::meet_at_ends(g, *ei, 0..g.edges.len() as u32).map(|x| x.0),
            );
            let on = next.get(ei).into_iter().flatten().flatten();
            mine.extend(on.flat_map(|n| n.chain()).map(|x| x.0));
            let ends = &g.edges[*ei as usize].points;
            let (own, other): (Vec<Hit>, Vec<Hit>) =
                (here.into_iter()).partition(|h| of_its_own(&mine, ends, h));
            here = own;
            let way = g.edges[*ei as usize].osm_way;
            let what = |_: &Hit| format!("the wall or portal of the tunnel of way {way}");
            report(TUNNEL_OTHER, key, other, &what, out);
        }
        hits.extend(here);
    }
    report(TUNNEL, key, hits, &plain("a tunnel's wall or portal"), out);
    let road = plain("the road of another tunnel");
    report(APART, key, apart, &road, out);
    let mut in_tunnel: BTreeMap<String, Vec<Hit>> = BTreeMap::new();

    let mut hits = Vec::new();
    for l in [&m.lamps.poles, &m.lamps.heads] {
        p.mesh(l, Vec3::ZERO, FOOT_M, &mut hits);
    }
    for cell in &m.lamps.lod {
        for l in &cell.near {
            p.mesh(l, Vec3::from(cell.origin), FOOT_M, &mut hits);
        }
    }
    report(LAMP, key, hits, &plain("street lamp"), out);

    let mut hits = Vec::new();
    for chunk in m
        .obstacles
        .chunks
        .iter()
        .filter(|o| !o.road && o.level != Some(ocw_assets::props::Level::Lod1))
    {
        p.mesh(&chunk.mesh, Vec3::from(chunk.origin), FOOT_M, &mut hits);
        if inside_of.cells.is_empty() {
            continue;
        }
        let mut seen = HashSet::new();
        for t in chunk.mesh.indices.as_chunks::<3>().0 {
            let v =
                t.map(|i| Vec3::from(chunk.mesh.positions[i as usize]) + Vec3::from(chunk.origin));
            tri_samples(&v, |q, y| {
                let g = ((q.x / STEP_M).round() as i32, (q.y / STEP_M).round() as i32);
                let at = Vec3::new(q.x, y, q.y);
                if !seen.contains(&g)
                    && let Some((on, up)) =
                        inside_of.holds(at.to_array().map(f64::from), 0.0, &|_, _| 0.0)
                {
                    seen.insert(g);
                    let l = in_tunnel.entry("post, fence or wall".into()).or_default();
                    l.push(Hit { at, up, on });
                }
            });
        }
    }
    // As drawn: a gate stands in the opening of its line, not on the line.
    let read = pkg
        .obstacles
        .as_ref()
        .and_then(|o| ocw_world::obstacles::resolved_tile(o, key));
    let read = read.as_deref();
    let line = |h: &Hit| {
        read.and_then(|t| {
            t.lines.iter().find(|l| {
                l.points.windows(2).any(|w| {
                    let (a, b) = (Vec2::from(w[0]), Vec2::from(w[1]));
                    let d = b - a;
                    let t = ((h.at.xz() - a).dot(d) / d.length_squared().max(1e-9)).clamp(0.0, 1.0);
                    (a + d * t).distance(h.at.xz()) <= LINE_REACH_M
                })
            })
        })
    };
    let (lines, posts): (Vec<Hit>, Vec<Hit>) = hits.into_iter().partition(|h| line(h).is_some());
    report(
        LINE,
        key,
        lines,
        &|h| line(h).map_or_else(String::new, |l| l.kind.label().to_string()),
        out,
    );
    let post = |h: &Hit| {
        read.into_iter()
            .flat_map(|t| &t.points)
            .min_by(|a, b| {
                let d = |p: [f32; 2]| Vec2::from(p).distance(h.at.xz());
                d(a.pos).total_cmp(&d(b.pos))
            })
            .map_or_else(|| "post".into(), |p| p.kind.label().to_string())
    };
    report(POST, key, posts, &post, out);

    // The ground detail that stands up (grit, twigs and leaves are too low
    // to be in the way, and lie on the road on purpose, 4.6.2 Q4).
    let bits = crate::ground_detail::tile_bits(
        &crate::ground_detail::Ctx {
            pkg,
            key,
            ground: &ground,
            solid: &m.ground_detail.solid,
            season: None,
            // A bit's reach (a rock's: 1 m) less the margin at the edge.
            keep: &|x, z| {
                p.beside(Vec2::new(x as f32, z as f32), 0.75)
                    || inside_of
                        .holds([x, 0.0, z], f64::INFINITY, &|_, _| 1.0)
                        .is_some()
            },
            roads: m.ground_detail.roads.as_deref(),
        },
        &crate::ground_detail::Params::STANDING,
    );
    for b in bits
        .iter()
        .filter(|b| !b.road && b.kind.reach(b.size) > 0.0)
    {
        let reach = f64::from(b.kind.reach(b.size));
        if let Some((on, up)) =
            inside_of.holds(b.pos.to_array().map(f64::from), reach, &|_, _| reach)
        {
            let l = in_tunnel.entry(b.kind.name().into()).or_default();
            l.push(Hit { at: b.pos, up, on });
        }
        let mut one = Vec::new();
        let (solid, _) = crate::ground_detail::meshes(std::slice::from_ref(b), Vec3::ZERO, false);
        p.mesh(&solid, Vec3::ZERO, FOOT_M, &mut one);
        let name = format!("{} {:.2} m big", b.kind.name(), b.size);
        let class = if b.kind == crate::ground_detail::Kind::Rock {
            DETAIL
        } else {
            VERGE
        };
        report(class, key, one, &|_| name.clone(), out);
    }

    // The plants' feet (their crowns over the lanes: `plants-check`); the
    // trees OSM maps stand where they are mapped.
    let mut hits: BTreeMap<&str, Vec<Hit>> = BTreeMap::new();
    let plants = ocw_world::road_clear::tile_all(pkg, key);
    // Inside a tunnel the mapped ones too: they stand on the hill over it.
    for (t, _) in &plants {
        let reach = |lo: f64, hi: f64| t.shape.crown_within(lo, hi).max(t.shape.trunk_m);
        if let Some((on, up)) = inside_of.holds(t.foot, t.shape.height_m, &reach) {
            let l = in_tunnel.entry(t.source.label().into()).or_default();
            let at = Vec3::from(t.foot.map(|v| v as f32));
            l.push(Hit { at, up, on });
        }
    }
    for (what, hits) in in_tunnel {
        report(IN_TUNNEL, key, hits, &|_| what.clone(), out);
    }
    for (t, _) in plants
        .into_iter()
        .filter(|(t, mapped)| !mapped && t.shape.height_m > f64::from(FOOT_M))
    {
        let q = Vec3::new(
            t.foot[0] as f32,
            t.foot[1] as f32 + (t.shape.height_m as f32 * 0.5).min(1.0),
            t.foot[2] as f32,
        );
        if let Some((on, up)) = p.holds(q, FOOT_M) {
            let l = hits.entry(t.source.label()).or_default();
            l.push(Hit { at: q, up, on });
        }
    }
    for (source, hits) in hits {
        report(PLANT, key, hits, &plain(source), out);
    }

    report(
        DRESS,
        key,
        dress(c, &p),
        &plain("the road's own verge or wall"),
        out,
    );
    if let (Some(g), Some(pj)) = (p.graph, pj) {
        report(
            NARROWED,
            key,
            narrowed(c, &p, &given_room(g, pj, edges)),
            &plain("a wall or verge where the road was narrowed"),
            out,
        );
    }
    if let Some(parked) = parked {
        report(
            VEHICLE,
            key,
            vehicles(&p, parked, key, size),
            &plain("parked vehicle"),
            out,
        );
    }
}

/// Everything in the clear profiles of `pkg`'s ways ([`KEYS`]; `value`:
/// m² of the road, `other`: the way), as both apps draw it (all tiles, or
/// `tiles`), the largest place of each class first.
pub fn measure_clear(pkg: &WorldPackage, tiles: Option<&BTreeSet<TileKey>>) -> RuleReport {
    let mut l = super::measure_each(pkg, &[clear_sweep(pkg, tiles)]);
    sorted(l.pop().unwrap_or_default())
}

/// [`measure_clear`] as one of several sweeps; its report [`sorted`].
pub(super) fn clear_sweep<'a>(
    pkg: &'a WorldPackage,
    tiles: Option<&BTreeSet<TileKey>>,
) -> super::Sweep<'a> {
    let parked = parked_cars(pkg);
    super::Sweep::new(tiles, move |c, pj, out| {
        clear(pkg, c, pj, parked.as_ref(), out);
    })
}

/// The ground as drawn: the tile's, and the earth over the ends of the
/// `tunnels` (their edges, as drawn) where that lies higher.
fn drawn_ground<'a>(
    pkg: &WorldPackage,
    pj: Option<&PackageJunctions>,
    ground: &'a TileGround<'_>,
    tunnels: impl Iterator<Item = (u32, &'a crate::tunnel::PackageTunnel)>,
) -> impl Fn(f64, f64) -> Option<f64> + 'a {
    let earth: Vec<crate::portal_earth::Earth> = tunnels
        .map(|(ei, t)| crate::portal_earth::earth(pkg, pj, ei, t))
        .filter(|e| !e.is_empty())
        .collect();
    move |x, z| {
        let e = earth.iter().filter_map(|e| e.height(x, z));
        ground.height(x, z).map(|g| e.fold(g, f64::max))
    }
}

/// The largest place of each class first.
pub(super) fn sorted(mut r: RuleReport) -> RuleReport {
    r.findings
        .sort_by(|a, b| a.key.cmp(b.key).then(b.value.total_cmp(&a.value)));
    r
}

#[cfg(test)]
mod tests;
