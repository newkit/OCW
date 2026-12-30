//! The road surfaces **as drawn**, as points for the world builder (spec
//! 4.8.6 *Rule: nothing obstructs the road*, stage 3): the ground and the
//! water are laid under what both apps draw – strips with their rounded
//! corners and joints, junction surfaces, places – instead of under the
//! package's strips alone, whose straight pieces leave the corners and the
//! squares out.

use std::collections::{BTreeSet, HashMap, HashSet};

use ocw_world::WorldPackage;
use ocw_world::graph::{Edge, VertexId};
use ocw_world::package::TileKey;
use ocw_world::tunnels::SectionKind;
use ocw_world::tunnels::hall::Hall;

use super::{Kind, on_cores, tile_roads, tri_samples};
use crate::junction_mesh::PackageJunctions;

/// The points (x, height, z) of every drawn carriageway of `pkg`, at most
/// [`STEP_M`](super::STEP_M) apart, that `want` takes; the heights are the
/// roads' (the drawn surface less the road lift). Not among them: the
/// roads inside tunnels ([`Roofed`]).
pub fn points(pkg: &WorldPackage, want: &(dyn Fn([f64; 3]) -> bool + Sync)) -> Vec<[f64; 3]> {
    let l = in_and_out(pkg, None, &|p, roof| roof.is_none() && want(p));
    l.into_iter().map(|(p, _)| p).collect()
}

/// Of the [`points`] one in each triangle of the terrain a tile's
/// carriageways lie over: which ground is under a road (all of them were 53
/// million on Tenerife, 2026-12-26: 5 GB). All tiles, or `tiles`.
pub fn touched(
    pkg: &WorldPackage,
    tiles: Tiles,
    want: &(dyn Fn([f64; 3]) -> bool + Sync),
) -> Vec<[f64; 3]> {
    let sp = pkg.spacing_m();
    let l = swept(pkg, tiles, &|_, _| {
        let mut had = HashSet::new();
        Box::new(move |p, roof| {
            let (x, z) = (p[0] / sp, p[2] / sp);
            let (fx, fz) = (x - x.floor(), z - z.floor());
            // (Whichever way a cell is split in two.)
            let at = (x.floor() as i64, z.floor() as i64, fx > fz, fx + fz > 1.0);
            roof.is_none() && !had.contains(&at) && want(p) && had.insert(at)
        })
    });
    l.into_iter().map(|(p, _)| p).collect()
}

/// Of the [`points`] one in each cube of `cell_m`, of all tiles or `tiles`.
pub fn thinned(
    pkg: &WorldPackage,
    tiles: Tiles,
    cell_m: f64,
    want: &(dyn Fn([f64; 3]) -> bool + Sync),
) -> Vec<[f64; 3]> {
    let l = swept(pkg, tiles, &|_, _| {
        let mut had = HashSet::new();
        Box::new(move |p, roof| {
            let at = p.map(|v| (v / cell_m).floor() as i64);
            roof.is_none() && !had.contains(&at) && want(p) && had.insert(at)
        })
    });
    l.into_iter().map(|(p, _)| p).collect()
}

/// The points of [`points`] the ground lies over, or nearer than `under_m`
/// below: what it is settled under. Not where the drawing cuts the ground
/// away ([`crate::tunnel_cut::structure_cut_pieces`]): in front of a portal
/// the hill stands between walls beside the road, and laid under the road it
/// would come off the tube behind the portal. Under a roof only what lies on
/// the road there: the cut begins a little over it, and what is higher is
/// cut away or the hill over the roof (nothing there with `roofed` false:
/// laying the ground again and again would eat into the hill). Of the many
/// points close together only those the ground lies highest over: a whole
/// island's took 4 GB (Tenerife, 2026-12-26). All tiles, or `tiles`.
pub fn buried(pkg: &WorldPackage, tiles: Tiles, under_m: f64, roofed: bool) -> Vec<[f64; 3]> {
    let l = swept(pkg, tiles, &|key, pj| {
        let mut cuts =
            super::clear::Cuts::of_tunnels(pkg, pj.map_or(&[], |j| j.passages.edges(key)));
        let mut worst: HashMap<[i32; 3], f64> = HashMap::new();
        Box::new(move |p, roof| {
            let Some(h) = pkg.surface_height(p[0], p[2]) else {
                return false;
            };
            let over = h - p[1];
            if over <= -under_m {
                return false;
            }
            // (Roads over each other apart: by their height too.)
            let cell = [p[0] / THIN_M, p[1] / 2.0, p[2] / THIN_M].map(|v| v.floor() as i32);
            if worst.get(&cell).is_some_and(|w| over < w + 0.005) {
                return false;
            }
            let counts = match roof {
                Some(_) => roofed && over < ON_FLOOR_M,
                None => !cuts.cuts(crate::to_vec3([p[0], h, p[2]])),
            };
            if counts {
                worst.insert(cell, over);
            }
            counts
        })
    });
    l.into_iter().map(|(p, _)| p).collect()
}

/// What of a tile's points is taken (a point with the roof over it).
pub(super) type Wanted<'a> = Box<dyn FnMut([f64; 3], Option<SectionKind>) -> bool + 'a>;

/// The points `want` takes, the roads inside tunnels too: each with the
/// roof over it, if it has one. All tiles, or `tiles`.
pub fn in_and_out(
    pkg: &WorldPackage,
    tiles: Tiles,
    want: &(dyn Fn([f64; 3], Option<SectionKind>) -> bool + Sync),
) -> Vec<([f64; 3], Option<SectionKind>)> {
    swept(pkg, tiles, &|_, _| Box::new(want))
}

/// So many tiles are swept with one set of junctions. The set keeps all it
/// has worked out, 3 MB a tile: 8 GB for the whole of Tenerife, whose build
/// ran out of memory in the checks on the finished package (2026-12-26).
pub(crate) const BATCH_TILES: usize = 384;

/// Only these tiles are swept (`None`: all): what stands on the road in the
/// others has not changed since the last look.
pub type Tiles<'a> = Option<&'a BTreeSet<TileKey>>;

/// The points each tile's `wanted` takes.
fn swept<'a>(
    pkg: &'a WorldPackage,
    tiles: Tiles,
    wanted: &(dyn Fn(TileKey, Option<&PackageJunctions>) -> Wanted<'a> + Sync),
) -> Vec<([f64; 3], Option<SectionKind>)> {
    swept_by(pkg, tiles, BATCH_TILES, wanted)
}

/// [`swept`], `batch` tiles at a time.
pub(super) fn swept_by<'a>(
    pkg: &'a WorldPackage,
    tiles: Tiles,
    batch: usize,
    wanted: &(dyn Fn(TileKey, Option<&PackageJunctions>) -> Wanted<'a> + Sync),
) -> Vec<([f64; 3], Option<SectionKind>)> {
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
    let keys: Vec<TileKey> = (pkg.tiles.keys().copied())
        .filter(|k| tiles.is_none_or(|t| t.contains(k)))
        .collect();
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut all = Vec::new();
    for keys in keys.chunks(batch.max(1)) {
        let pj = PackageJunctions::new(pkg);
        let per = on_cores(keys, workers, |k| {
            let t = tile_roads(pkg, pj.as_ref(), *k);
            let mut want = wanted(*k, pj.as_ref());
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
        all.extend(per.into_iter().flatten());
    }
    all
}

/// The tunnels' roads where they have a roof (all of a tunnel before the
/// builder made its sections, `ocw_world::tunnels::TunnelSections`): the
/// ground over them is the hill. A piece of a strip, a joint or a square
/// reaching into a portal lies there; laying the hill under it dug the
/// tube out (Liechtenstein, 2026-12-25: 17 m deep).
pub(crate) struct Roofed {
    pieces: Vec<RoofedPiece>,
    cells: HashMap<(i64, i64), Vec<u32>>,
    /// The squares under the hill, with their own roof.
    halls: Halls,
}

/// The rooms of the squares under a hill ([`ocw_world::tunnels::hall`]).
#[derive(Default)]
pub(super) struct Halls(Vec<(Hall, [[f64; 2]; 2])>);

impl Halls {
    /// Those that reach into the box from `lo` to `hi`.
    pub(super) fn within(pkg: &WorldPackage, lo: [f64; 2], hi: [f64; 2]) -> Self {
        let all = ocw_world::road_clear::halls(pkg, lo, hi).into_iter();
        Self(all.map(|h| (h.bounds(), h)).map(|(b, h)| (h, b)).collect())
    }

    /// How far (x, y, z) `p` lies over the floor of the hall it is over or
    /// in (m).
    pub(super) fn over(&self, p: [f64; 3]) -> Option<f64> {
        let q = [p[0], p[2]];
        (self.0.iter())
            .filter(|(_, [lo, hi])| (0..2).all(|k| (lo[k]..=hi[k]).contains(&q[k])))
            .filter_map(|(h, _)| Some(p[1] - h.floor_at(q)?))
            .min_by(|a, b| a.abs().total_cmp(&b.abs()))
    }
}

/// A straight piece of a roofed road.
struct RoofedPiece {
    /// Both ends of its axis (x, height, z).
    ends: [[f64; 3]; 2],
    /// Whether the roof ends there and nothing before it is roofed.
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
/// Of the points in a square of this side (m) the worst is enough.
const THIN_M: f64 = 0.5;
/// Ground up to this high over a tube's road lies on its floor (m).
const ON_FLOOR_M: f64 = 0.5;
/// This near beside and over a roofed road (m) is in its tube.
const ROOFED_BESIDE_M: f64 = 1.0;

impl Roofed {
    /// All of `pkg`.
    fn new(pkg: &WorldPackage) -> Self {
        let edges = pkg.graph.iter().flat_map(|g| &g.edges);
        Self::of(
            pkg,
            edges.filter(|e| e.tunnel).collect(),
            [[f64::NEG_INFINITY; 2], [f64::INFINITY; 2]],
        )
    }

    /// The `tunnels`, and the halls in the box from `lo` to `hi`. A tunnel
    /// that goes on in one that is not among them ends there.
    pub(crate) fn of(pkg: &WorldPackage, tunnels: Vec<&Edge>, [lo, hi]: [[f64; 2]; 2]) -> Self {
        let mut out = Self {
            pieces: Vec::new(),
            cells: HashMap::new(),
            halls: Halls::within(pkg, lo, hi),
        };
        let cell = |v: f64| (v / ROOFED_CELL_M).floor() as i64;
        let sections = pkg.look.tunnels.as_ref();
        let kind_at = |e: &Edge, s: f64| {
            sections
                .and_then(|t| t.edges.get(&e.id.0))
                .and_then(|l| l.iter().find(|x| x.from <= s && s <= x.to))
                .map_or(SectionKind::Bored, |x| x.kind)
        };
        let tunnels =
            || (tunnels.iter().copied()).filter(|e| e.points.len() >= 2 && !e.profile.is_empty());
        // How many tunnels are roofed up to each vertex: from two on the
        // roof goes on there.
        let mut meet: HashMap<VertexId, usize> = HashMap::new();
        for e in tunnels() {
            for (v, s) in [(e.from, 0.0), (e.to, e.length_m())] {
                *meet.entry(v).or_default() += usize::from(kind_at(e, s) != SectionKind::Open);
            }
        }
        for e in tunnels() {
            let e = &*ocw_world::tunnels::unhooked(e);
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
                let opens = |k: usize| kind_of(k) == SectionKind::Open;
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
    /// piece at its height, else the hall's.
    pub(crate) fn holds(&self, p: [f64; 3]) -> Option<SectionKind> {
        self.in_tube(p).or_else(|| {
            let by = self.halls.over(p)?;
            (by.abs() < ROOFED_BESIDE_M).then_some(SectionKind::Box)
        })
    }

    fn in_tube(&self, p: [f64; 3]) -> Option<SectionKind> {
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
