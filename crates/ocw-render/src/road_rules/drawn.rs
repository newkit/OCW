//! The road surfaces **as drawn**, as points for the world builder (spec
//! 4.8.6 *Rule: nothing obstructs the road*, stage 3): the ground and the
//! water are laid under what both apps draw – strips with their rounded
//! corners and joints, junction surfaces, places – instead of under the
//! package's strips alone, whose straight pieces leave the corners and the
//! squares out.

use std::collections::HashMap;

use ocw_world::WorldPackage;
use ocw_world::graph::{Edge, VertexId};
use ocw_world::package::TileKey;
use ocw_world::tunnels::{BOX_ROOF_M, SectionKind};

use super::{Kind, on_cores, tile_roads, tri_samples};
use crate::junction_mesh::PackageJunctions;

/// The points (x, height, z) of every drawn carriageway of `pkg`, at most
/// [`STEP_M`](super::STEP_M) apart, that `want` takes; the heights are the
/// roads' (the drawn surface less the road lift). Not among them: the
/// roads inside tunnels ([`Roofed`]).
pub fn points(pkg: &WorldPackage, want: &(dyn Fn([f64; 3]) -> bool + Sync)) -> Vec<[f64; 3]> {
    let l = in_and_out(pkg, &|p, roof| roof.is_none() && want(p));
    l.into_iter().map(|(p, _)| p).collect()
}

/// The points of [`points`] the ground lies over, or nearer than `under_m`
/// below: what it is settled under. Among them the road in a box where the
/// ground slopes in at its mouth under its roof. A bored tube and a gallery
/// are cut out of the ground when drawn
/// ([`crate::tunnel_cut::structure_cut_pieces`]) from their floor up: there
/// only what lies on the floor.
pub fn buried(pkg: &WorldPackage, under_m: f64) -> Vec<[f64; 3]> {
    let over = |p: [f64; 3]| pkg.surface_height(p[0], p[2]).map(|h| h - p[1]);
    let l = in_and_out(pkg, &|p, roof| {
        let top = match roof {
            None => f64::INFINITY,
            Some(SectionKind::Box) => BOX_ROOF_M,
            Some(_) => ON_FLOOR_M,
        };
        over(p).is_some_and(|h| h > -under_m && h < top)
    });
    l.into_iter().map(|(p, _)| p).collect()
}

/// The points `want` takes, the roads inside tunnels too: each with the
/// roof over it, if it has one.
pub fn in_and_out(
    pkg: &WorldPackage,
    want: &(dyn Fn([f64; 3], Option<SectionKind>) -> bool + Sync),
) -> Vec<([f64; 3], Option<SectionKind>)> {
    let pj = PackageJunctions::new(pkg);
    let roofed = Roofed::new(pkg);
    // The tunnels' roads by their tile (no strips: their tubes draw them).
    let size = f64::from(pkg.tile_size_m);
    let mut tunnels: HashMap<TileKey, Vec<u32>> = HashMap::new();
    for (i, e) in pkg.graph.iter().flat_map(|g| g.edges.iter().enumerate()) {
        if let (true, Some(p)) = (e.tunnel, e.points.first()) {
            let key = TileKey::containing(*p, size);
            tunnels.entry(key).or_default().push(i as u32);
        }
    }
    let keys: Vec<TileKey> = pkg.tiles.keys().copied().collect();
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let per = on_cores(&keys, workers, |k| {
        let t = tile_roads(pkg, pj.as_ref(), *k);
        let mut out = Vec::new();
        let bare = match (&pkg.graph, tunnels.get(k)) {
            (Some(g), Some(l)) => super::clear::tunnel_roads(g, l),
            _ => Default::default(),
        };
        for tri in t.index.of_kind(Kind::Surface).chain(&bare.tris) {
            tri_samples(&tri.v, |q, y| {
                let p = [
                    f64::from(q.x),
                    f64::from(y - crate::ROAD_SURFACE_LIFT_M),
                    f64::from(q.y),
                ];
                let roof = roofed.holds(p);
                if want(p, roof) {
                    out.push((p, roof));
                }
            });
        }
        out
    });
    per.into_iter().flatten().collect()
}

/// The tunnels' roads where they have a roof (all of a tunnel before the
/// builder made its sections, `ocw_world::tunnels::TunnelSections`): the
/// ground over them is the hill. A piece of a strip, a joint or a square
/// reaching into a portal lies there; laying the hill under it dug the
/// tube out (Liechtenstein, 2026-12-25: 17 m deep).
struct Roofed {
    pieces: Vec<RoofedPiece>,
    cells: HashMap<(i64, i64), Vec<u32>>,
}

/// A straight piece of a roofed road.
struct RoofedPiece {
    /// Both ends of its axis (x, height, z).
    ends: [[f64; 3]; 2],
    /// Whether the roof ends there and nothing before it is roofed (but not
    /// before a bored stretch inside a tunnel: its approach is cut out of
    /// the ground too, [`crate::tunnel_cut::PORTAL_APPROACH_M`]).
    /// Everywhere else the pieces overlap, or a bend's outer side is left
    /// between two of them and the hill dug away over it (Andorra,
    /// 2026-12-26: 450 m deep).
    mouth: [bool; 2],
    /// Half the width with [`ROOFED_BESIDE_M`].
    half: f64,
    kind: SectionKind,
}

/// Pieces of the tunnels' axes, their grid (m).
const ROOFED_STEP_M: f64 = 2.0;
const ROOFED_CELL_M: f64 = 16.0;
/// Ground up to this high over a tube's road lies on its floor (m).
const ON_FLOOR_M: f64 = 0.5;
/// This near beside, over and (a bored tube, whose approach is cut out too)
/// before a roofed road (m) is in its portal.
const ROOFED_BESIDE_M: f64 = 1.0;

impl Roofed {
    fn new(pkg: &WorldPackage) -> Self {
        let mut out = Self {
            pieces: Vec::new(),
            cells: HashMap::new(),
        };
        let cell = |v: f64| (v / ROOFED_CELL_M).floor() as i64;
        let sections = pkg.look.tunnels.as_ref();
        let kind_at = |e: &Edge, s: f64| {
            sections
                .and_then(|t| t.edges.get(&e.id.0))
                .and_then(|l| l.iter().find(|x| x.from <= s && s <= x.to))
                .map_or(SectionKind::Bored, |x| x.kind)
        };
        let tunnels = || {
            (pkg.graph.iter().flat_map(|g| &g.edges))
                .filter(|e| e.tunnel && e.points.len() >= 2 && !e.profile.is_empty())
        };
        // How many tunnels are roofed up to each vertex: from two on the
        // roof goes on there.
        let mut meet: HashMap<VertexId, usize> = HashMap::new();
        for e in tunnels() {
            for (v, s) in [(e.from, 0.0), (e.to, e.length_m())] {
                *meet.entry(v).or_default() += usize::from(kind_at(e, s) != SectionKind::Open);
            }
        }
        for e in tunnels() {
            let len = e.length_m();
            let n = (len / ROOFED_STEP_M).ceil().max(1.0) as usize;
            let at = |k: usize| {
                let s = len * k as f64 / n as f64;
                let p = ocw_world::tunnels::point_dir(&e.points, s).0;
                [p[0], e.height_at(s).unwrap_or(0.0), p[1]]
            };
            let r = e.width_m / 2.0 + ROOFED_BESIDE_M;
            let kind_of = |k: usize| kind_at(e, len * (k as f64 + 0.5) / n as f64);
            let ends = |v: VertexId| meet.get(&v).is_none_or(|m| *m < 2);
            for k in 0..n {
                let kind = kind_of(k);
                if kind == SectionKind::Open {
                    continue;
                }
                let opens =
                    |k: usize| kind != SectionKind::Bored && kind_of(k) == SectionKind::Open;
                let mouth = [
                    if k == 0 { ends(e.from) } else { opens(k - 1) },
                    if k + 1 == n { ends(e.to) } else { opens(k + 1) },
                ];
                let (a, b) = (at(k), at(k + 1));
                let i = out.pieces.len() as u32;
                out.pieces.push(RoofedPiece {
                    ends: [a, b],
                    mouth,
                    half: r,
                    kind,
                });
                for x in cell(a[0].min(b[0]) - r)..=cell(a[0].max(b[0]) + r) {
                    for z in cell(a[2].min(b[2]) - r)..=cell(a[2].max(b[2]) + r) {
                        out.cells.entry((x, z)).or_default().push(i);
                    }
                }
            }
        }
        out
    }

    /// The roof over the road point `p`, if it has one: that of the nearest
    /// piece at its height.
    fn holds(&self, p: [f64; 3]) -> Option<SectionKind> {
        let cell = |v: f64| (v / ROOFED_CELL_M).floor() as i64;
        let q = [p[0], p[2]];
        let near = self.cells.get(&(cell(p[0]), cell(p[2])))?;
        let (piece, _) = near
            .iter()
            .map(|&i| &self.pieces[i as usize])
            .filter(|x| {
                let [a, b] = x.ends.map(|e| e[1]);
                (a.min(b) - 1.0..a.max(b) + 1.0).contains(&p[1])
            })
            .map(|x| {
                let [a, b] = x.ends.map(|e| [e[0], e[2]]);
                (x, ocw_world::obstacles::segment_distance(q, a, b))
            })
            .filter(|(x, d)| *d < x.half)
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        let [a, b] = piece.ends;
        let d = [b[0] - a[0], b[2] - a[2]];
        let along = (q[0] - a[0]) * d[0] + (q[1] - a[2]) * d[1];
        let out = (piece.mouth[0] && along < 0.0)
            || (piece.mouth[1] && along > d[0] * d[0] + d[1] * d[1]);
        (!out).then_some(piece.kind)
    }
}
