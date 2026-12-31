//! Bridge meshes (spec §4.8.6): the structures of a package's `BRDG`
//! section, built by `ocw_world::bridges::bridge_mesh` and drawn here
//! with the house material (`building.wesl`, `structure.wesl`; realism plan
//! TX2b): every vertex carries its texture coordinates in metres, its
//! material's layer and its colour. What a piece is made of is decided in
//! [`ocw_world::looks::bridge_look`]; without a material library the same
//! meshes show the plain colours.

use ocw_world::bridges::{Bridge, BridgePiece, bridge_mesh};
use ocw_world::looks::bridge_look;
use ocw_world::package::{TileKey, WorldPackage};

use crate::package::MeshArrays;
use bevy::math::Vec2;

pub use ocw_world::bridges::bridges_near;

/// The meshes of `bridges` (each with the paint of its steel, linear), in
/// package metres: colours with the share of rain and snow in the alpha,
/// second coordinates with the material code ([`bridge_look::code`]) and no
/// window style.
pub fn bridge_arrays(bridges: &[(&Bridge, [f32; 3])]) -> MeshArrays {
    let mut m = MeshArrays::default();
    for &(b, paint) in bridges {
        let material = bridge_look::drawn_material(b, bridge_look::STONE_ON_SMALL_BRIDGES);
        let turned;
        let b = if material == b.material {
            b
        } else {
            turned = Bridge {
                material,
                ..b.clone()
            };
            &turned
        };
        let g = bridge_mesh(b);
        let base = m.positions.len() as u32;
        for (i, &piece) in g.pieces.iter().enumerate() {
            let finish = bridge_look::finish(piece, material);
            let [r, gr, bl] = bridge_look::colour(piece, material, paint);
            m.colors.push([r, gr, bl, bridge_look::exposure(b, &g, i)]);
            m.uvs.push(bridge_look::place(&g, i, finish));
            m.uvs_b.push([
                f32::from(bridge_look::code(piece, finish)),
                bridge_look::edge_cm(&g, i, finish),
            ]);
        }
        m.positions.extend_from_slice(&g.positions);
        m.normals.extend_from_slice(&g.normals);
        // The deck's top (nearly all under the road) and underside last:
        // the sides and parapets drawn before hide most of them, and the
        // GPU shades only what is seen.
        let late = |t: &[u32; 3]| {
            let piece = g.pieces[t[0] as usize];
            matches!(piece, BridgePiece::DeckTop | BridgePiece::Underside)
        };
        let (triangles, _) = g.indices.as_chunks::<3>();
        let first = triangles.iter().filter(|t| !late(t));
        let ordered = first.chain(triangles.iter().filter(|t| late(t))).flatten();
        m.indices.extend(ordered.map(|i| i + base));
    }
    m
}

/// A road surface lying on a deck may lie this far under the deck's own
/// height (m): a junction surface or a place over the bridge's road is
/// shaped on its own and can lie up to a metre lower than the deck (the
/// Escaldes ring and the Pont de Madrid, 2026-12-21); a road passing under
/// a bridge lies at least the deck's thickness and a clearance lower.
pub const DECK_SURFACE_BELOW_M: f32 = 1.5;
/// … or this far above it (m).
pub const DECK_SURFACE_ABOVE_M: f32 = 0.3;

/// Whether a road edge point lies on a bridge deck (horizontally within
/// its half width plus its kerbs, from [`DECK_SURFACE_BELOW_M`] under its
/// height to [`DECK_SURFACE_ABOVE_M`] above): such points get no verge,
/// no skirt and no sidewalk into the air – the deck has its own sides.
pub fn on_deck(bridges: &[&Bridge], p: [f32; 3]) -> bool {
    bridges.iter().any(|b| {
        b.deck_near(p[0], p[2]).is_some_and(|(d, y)| {
            d <= b.width_m / 2.0 + ocw_world::bridges::KERB_M
                && (-DECK_SURFACE_BELOW_M..DECK_SURFACE_ABOVE_M).contains(&(p[1] - y))
        })
    })
}

/// A deck's top lies at least this far under every road surface drawn on
/// it (m; decision 2026-12-21: no concrete on a road surface).
pub const DECK_UNDER_SURFACE_M: f32 = 0.05;
/// A road surface less than this above a deck's top lies on it as one
/// plane (it flickers) or under it (m): the deck goes down. The bridge's
/// own road is drawn 3 cm above the top (`DECK_TOP_BELOW_M` and the road
/// lift), but where it meets a bigger way its end lies on that one's
/// surface ([`crate::one_surface`]), a few centimetres lower, and the
/// road slopes there from its last row on: so the deck keeps
/// [`DECK_UNDER_SURFACE_M`] under it too.
pub const DECK_COPLANAR_M: f32 = 0.04;
/// Decks are settled at points at most this far apart (m).
const SETTLE_STEP_M: f32 = 0.5;

/// Owners in [`deck_surfaces`]' index from this one up are road strips
/// (below: junction surfaces by vertex; from `u32::MAX` down: places).
const STRIP_OWNER: u32 = 1 << 30;
/// Another road's strip under a deck counts as lying on it only this far
/// down (m): a road meeting the deck at its end. A road lower than this
/// passes under the bridge or overlaps it (4.8.6 Q2): the deck stays. The
/// bridge's own road ([`own_strips`]) counts as far down as the junction
/// surfaces and places ([`DECK_SURFACE_BELOW_M`]).
pub const DECK_STRIP_BELOW_M: f32 = 0.3;

/// A bridge looks at the road surfaces within this of its own width (m:
/// the kerb and the railings' probes, a metre beyond it at most).
const DECK_NEAR_M: f32 = 3.0;

/// The box of `points`.
fn box_of(points: impl Iterator<Item = Vec2>) -> [Vec2; 2] {
    points.fold([Vec2::INFINITY, Vec2::NEG_INFINITY], |[lo, hi], p| {
        [lo.min(p), hi.max(p)]
    })
}

/// The drawn road surfaces near tile `key` a deck may carry: the stored
/// places (as drawn, [`ocw_world::junction::JunctionSet::place_shown`]),
/// the junction surfaces of the vertices of the edges reaching the tile
/// and its neighbours (not those a place takes in) and the road strips
/// `strips` (the package's, of the tile and its neighbours), lifted as
/// drawn. Only those that come within [`DECK_NEAR_M`] of the box of one of
/// the bridges `decks`: a surface elsewhere is never asked for, and is not
/// made.
pub fn deck_surfaces(
    g: &ocw_world::graph::RoadGraph,
    pj: &crate::junction_mesh::PackageJunctions,
    key: TileKey,
    strips: &[&ocw_world::package::RoadStrip],
    decks: &[&Bridge],
) -> crate::carriageways::Carriageways {
    let lift = crate::ROAD_SURFACE_LIFT_M;
    let boxes: Vec<[Vec2; 2]> = decks
        .iter()
        .map(|b| {
            let r = Vec2::splat(b.width_m / 2.0 + DECK_NEAR_M);
            let [lo, hi] = box_of(b.points.iter().map(|p| Vec2::new(p[0], p[2])));
            [lo - r, hi + r]
        })
        .collect();
    let near = |[lo, hi]: [Vec2; 2]| {
        boxes
            .iter()
            .any(|[a, b]| lo.cmple(*b).all() && hi.cmpge(*a).all())
    };
    let v2 = |p: [f64; 2]| Vec2::new(p[0] as f32, p[1] as f32);
    let mut out = crate::carriageways::Carriageways::default();
    for (k, s) in strips.iter().enumerate() {
        let n = s.points.len();
        if n < 2 {
            continue;
        }
        let half = s.width_m / 2.0;
        let [lo, hi] = box_of(s.points.iter().map(|p| Vec2::new(p[0], p[2])));
        if !near([lo - half, hi + half]) {
            continue;
        }
        let edges: Vec<[bevy::math::Vec3; 2]> = (0..n)
            .map(|i| {
                let (a, c) = (s.points[i.saturating_sub(1)], s.points[(i + 1).min(n - 1)]);
                let d = Vec2::new(c[0] - a[0], c[2] - a[2]).normalize_or_zero();
                let r = bevy::math::Vec3::new(-d.y, 0.0, d.x) * half;
                let p = bevy::math::Vec3::from(s.points[i]) + bevy::math::Vec3::Y * lift;
                [p - r, p + r]
            })
            .collect();
        out.add_edges(&edges, STRIP_OWNER + k as u32);
    }
    let mut places = std::collections::BTreeSet::new();
    let mut vertices = std::collections::BTreeSet::new();
    for dz in -1..=1 {
        for dx in -1..=1 {
            let k = TileKey {
                x: key.x + dx,
                z: key.z + dz,
            };
            places.extend(pj.places_reaching(k).iter().copied());
            for &e in pj.tile_edges(k) {
                if let Some(e) = g.edges.get(e as usize) {
                    vertices.insert(e.from.0 as usize);
                    vertices.insert(e.to.0 as usize);
                }
            }
        }
    }
    let placed = pj.set.has_places();
    for v in vertices {
        if pj.set.stored_box(g, v).is_some_and(|b| !near(b.map(v2))) {
            continue;
        }
        if let Some(p) = pj.set.own_patch(g, v) {
            if placed && pj.set.patch_place(p.vertex).is_some() {
                continue;
            }
            out.add_mesh(&p.vertices, &p.triangles, lift, v as u32);
        }
    }
    for i in places {
        let away = pj
            .set
            .place_scan(i as usize)
            .is_some_and(|p| !near([p.lo, p.hi].map(v2)));
        if away {
            continue;
        }
        if let Some(sf) = pj.set.place_shown(g, i as usize) {
            out.add_mesh(&sf.vertices, &sf.triangles, lift, u32::MAX - i);
        }
    }
    out
}

/// The owners in [`deck_surfaces`]' index (built from `strips`) of the
/// strips that are `b`'s own road: at least two of their points on the
/// deck (within half its width of its axis) running along it. A road
/// crossing over or under the bridge meets the axis at one place.
pub fn own_strips(b: &Bridge, strips: &[&ocw_world::package::RoadStrip]) -> Vec<u32> {
    let axis: Vec<Vec2> = b.points.iter().map(|p| Vec2::new(p[0], p[2])).collect();
    if axis.len() < 2 {
        return Vec::new();
    }
    let half = b.width_m / 2.0;
    let along = |q: Vec2, d: Vec2| {
        axis.windows(2).any(|w| {
            let (a, c) = (w[0], w[1]);
            let ac = c - a;
            let l2 = ac.length_squared();
            if l2 <= 0.0 {
                return false;
            }
            let t = ((q - a).dot(ac) / l2).clamp(0.0, 1.0);
            q.distance(a + ac * t) <= half && d.dot(ac / l2.sqrt()).abs() > 0.9
        })
    };
    strips
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            let n = s.points.len();
            n >= 2
                && (0..n)
                    .filter(|&i| {
                        let (a, c) = (s.points[i.saturating_sub(1)], s.points[(i + 1).min(n - 1)]);
                        let d = Vec2::new(c[0] - a[0], c[2] - a[2]).normalize_or_zero();
                        along(Vec2::new(s.points[i][0], s.points[i][2]), d)
                    })
                    .count()
                    >= 2
        })
        .map(|(k, _)| STRIP_OWNER + k as u32)
        .collect()
}

/// `b` with its deck settled under the road surfaces drawn on it
/// (decision 2026-12-21: no concrete on a road surface): where a junction
/// surface or a place – shaped on its own – lies on the deck lower than
/// the deck's top, the deck goes down to [`DECK_UNDER_SURFACE_M`] under
/// it (its points every [`SETTLE_STEP_M`], each probed across the deck's
/// whole width), so its top never shows on or through the road. A road
/// passing under the bridge (more than [`DECK_SURFACE_BELOW_M`] lower)
/// and the bridge's own road on it (above the top) leave it as it is;
/// its own road drawn lower than the deck (`own`, the owners of
/// [`own_strips`]) takes the deck down with it like a place.
/// `None`: nothing to settle.
pub fn settled_deck(
    b: &Bridge,
    surfaces: &crate::carriageways::Carriageways,
    own: &[u32],
) -> Option<Bridge> {
    use ocw_world::bridges::{DECK_TOP_BELOW_M, KERB_M};
    if surfaces.is_empty() || b.points.len() < 2 {
        return None;
    }
    // Points at most SETTLE_STEP_M apart (the along distances, horizontal,
    // stay as they are: railing runs and piers keep their places).
    let mut pts: Vec<[f32; 3]> = vec![b.points[0]];
    for w in b.points.windows(2) {
        let (a, c) = (w[0], w[1]);
        let l = (c[0] - a[0]).hypot(c[2] - a[2]);
        let n = (l / SETTLE_STEP_M).ceil().max(1.0) as usize;
        for k in 1..=n {
            let t = k as f32 / n as f32;
            pts.push([
                a[0] + (c[0] - a[0]) * t,
                a[1] + (c[1] - a[1]) * t,
                a[2] + (c[2] - a[2]) * t,
            ]);
        }
    }
    let half = b.width_m / 2.0 + KERB_M;
    let n = pts.len();
    let mut moved = false;
    let mut out = pts.clone();
    for i in 0..n {
        let (a, c) = (pts[i.saturating_sub(1)], pts[(i + 1).min(n - 1)]);
        let d = Vec2::new(c[0] - a[0], c[2] - a[2]).normalize_or_zero();
        let right = Vec2::new(-d.y, d.x);
        let top = pts[i][1] - DECK_TOP_BELOW_M;
        let mut low = f32::INFINITY;
        for k in -4..=4 {
            let q = Vec2::new(pts[i][0], pts[i][2]) + right * (half * k as f32 / 4.0);
            for (owner, h) in surfaces.at(q) {
                let below = if (STRIP_OWNER..u32::MAX / 2 + STRIP_OWNER).contains(&owner)
                    && !own.contains(&owner)
                {
                    DECK_STRIP_BELOW_M
                } else {
                    DECK_SURFACE_BELOW_M
                };
                if (top - below..top + DECK_COPLANAR_M).contains(&h) {
                    low = low.min(h);
                }
            }
        }
        if low.is_finite() {
            out[i][1] = low - DECK_UNDER_SURFACE_M + DECK_TOP_BELOW_M;
            moved = true;
        }
    }
    if !moved {
        return None;
    }
    evened(&pts, &mut out);
    // The railings stop where a junction surface or a place lies on the
    // deck under them: settled under it, the deck would stand them on
    // the road (the builder's cut, `ocw_world::bridge_clip`, saw such a
    // surface only within 0.5 m under the railing's foot).
    let is_strip = |o: u32| (STRIP_OWNER..u32::MAX / 2 + STRIP_OWNER).contains(&o);
    let len = b.length_m();
    let off = half - ocw_world::bridges::PARAPET_T_M / 2.0;
    let reach = ocw_world::bridges::PARAPET_T_M / 2.0 + RAIL_CLEAR_M;
    let blocked = |side: usize, along: f32, (off, reach): (f32, f32)| {
        let sign = if side == 0 { -1.0 } else { 1.0 };
        let p = b.side_point(along, sign * off);
        let q = b.side_point(along, sign * (off + 1.0));
        let out = Vec2::new(q[0] - p[0], q[2] - p[2]).normalize_or_zero();
        let foot = p[1] - DECK_TOP_BELOW_M;
        [-reach, 0.0, reach].iter().any(|&t| {
            surfaces.at(Vec2::new(p[0], p[2]) + out * t).any(|(o, h)| {
                !is_strip(o) && (foot - DECK_SURFACE_BELOW_M..foot + 1.0).contains(&h)
            })
        })
    };
    let mut rails: ocw_world::bridges::RailRuns = [Vec::new(), Vec::new()];
    let mut cut = false;
    for (side, runs) in rails.iter_mut().enumerate() {
        for [from, to] in b.rail_runs(side) {
            let mut start: Option<f32> = None;
            let n = ((to - from) / RAIL_STEP_M).ceil().max(1.0) as usize;
            for k in 0..=n {
                let a = (from + (to - from) * k as f32 / n as f32).min(len);
                let free = !blocked(side, a, (off, reach));
                cut |= !free;
                match (start, free) {
                    (None, true) => start = Some(a),
                    (Some(s0), false) => {
                        if a - s0 >= ocw_world::bridge_clip::MIN_RUN_M {
                            runs.push([s0, a]);
                        }
                        start = None;
                    }
                    _ => {}
                }
            }
            if let Some(s0) = start
                && to - s0 >= ocw_world::bridge_clip::MIN_RUN_M
            {
                runs.push([s0, to]);
            }
        }
    }
    // The barriers in the strips beside other ways too.
    let mut sides = b.sides.clone();
    sides.barriers = (b.sides.barriers.iter())
        .flat_map(|r| {
            let (half, _) = ocw_world::bridges::railing_half_and_inset(r.railing);
            let reach = half + ocw_world::bridge_clip::strips::STRIP_CLEAR_M as f32;
            r.parts(
                RAIL_STEP_M,
                ocw_world::bridge_clip::strips::STUB_M,
                |[a, off]| !blocked(usize::from(r.side), a, (off, reach)),
            )
        })
        .collect();
    if cut {
        // No stubs of what was cut here (at an end where the bridge goes on
        // on the next one, a shorter piece is part of a longer railing).
        let joined = [0usize, 1].map(|k| {
            let end = b.points[if k == 0 { 0 } else { b.points.len() - 1 }];
            b.abutment_foot_y[k] > end[1]
        });
        for (side, runs) in rails.iter_mut().enumerate() {
            let before = b.rail_runs(side);
            let (old, new) = std::mem::take(runs)
                .into_iter()
                .partition(|r| before.contains(r));
            *runs = old;
            runs.extend(ocw_world::bridge_clip::strips::without_stubs(
                new, len, joined,
            ));
            runs.sort_by(|a, b| a[0].total_cmp(&b[0]));
        }
    }
    Some(Bridge {
        points: out,
        sides,
        rails: if cut { Some(rails) } else { b.rails.clone() },
        ..b.clone()
    })
}

/// How far along a deck its settling is evened out (m), and at most how much
/// lower than need be a point goes for it (m).
const EVEN_M: f32 = 1.0;
const EVEN_DOWN_M: f32 = 0.2;

/// Evens out how far the points of a deck went down (`from` → `to`): beside
/// a bend a point's probes reach onto the lower leg of a steep path, and that
/// one point went down alone – the railings and the deck's edge waved
/// (footbridges near Steg, 2026-12-29). Never higher than it was.
fn evened(from: &[[f32; 3]], to: &mut [[f32; 3]]) {
    let mut along = vec![0.0f32; from.len()];
    for i in 1..from.len() {
        let (a, b) = (from[i - 1], from[i]);
        along[i] = along[i - 1] + (b[0] - a[0]).hypot(b[2] - a[2]);
    }
    let down: Vec<f32> = from.iter().zip(&*to).map(|(a, b)| b[1] - a[1]).collect();
    // The lowest within reach, then the mean of those: at every point one
    // that is no higher than its own.
    let near = |i: usize, v: &[f32]| -> Vec<f32> {
        let reach = |k: &usize| (along[*k] - along[i]).abs() <= EVEN_M + 1e-3;
        (0..v.len()).filter(reach).map(|k| v[k]).collect()
    };
    let low: Vec<f32> = (0..down.len())
        .map(|i| near(i, &down).into_iter().fold(f32::INFINITY, f32::min))
        .collect();
    for (i, p) in to.iter_mut().enumerate() {
        let v = near(i, &low);
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        p[1] = from[i][1] + mean.max(down[i] - EVEN_DOWN_M).min(down[i]);
    }
}

/// `b` with a thinner deck where a way passing under it would lack its
/// headroom (decision 2026-12-23, spec 4.8.6 *Rule: a way under a road
/// stays open*): the underside keeps the way's headroom above its surface
/// as far as [`DECK_MIN_M`](ocw_world::passages::DECK_MIN_M) of deck
/// allows. `ways`: the roads around it. `None`: thick as it is.
pub fn cleared_deck(b: &Bridge, ways: &ocw_world::passages::LowerWays) -> Option<Bridge> {
    use ocw_world::bridges::{DECK_TOP_BELOW_M, KERB_M};
    use ocw_world::passages::DECK_MIN_M;
    if ways.is_empty() || b.points.len() < 2 {
        return None;
    }
    let (len, half) = (b.length_m(), b.width_m / 2.0 + KERB_M);
    let n = (len / SETTLE_STEP_M).ceil().max(1.0) as usize;
    let mut deck = f64::from(b.deck_m);
    for i in 0..=n {
        let along = len * i as f32 / n as f32;
        for k in -4..=4 {
            let p = b.side_point(along, half * k as f32 / 4.0);
            let top = f64::from(p[1] - DECK_TOP_BELOW_M);
            if let Some(u) = ways.under_within([f64::from(p[0]), f64::from(p[2])], top, 0.0) {
                deck = deck.min((u.gap - u.headroom).max(DECK_MIN_M));
            }
        }
    }
    let deck = deck as f32;
    (deck < b.deck_m - 1e-3).then(|| Bridge {
        deck_m: deck,
        ..b.clone()
    })
}

/// The roads around a bridge ([`cleared_deck`]).
pub fn ways_under(
    pkg: &WorldPackage,
    pj: &crate::junction_mesh::PackageJunctions,
    b: &Bridge,
) -> ocw_world::passages::LowerWays {
    let Some(g) = pkg.graph.as_deref() else {
        return Default::default();
    };
    // (An abutment reaches a little beyond the deck.)
    let r = f64::from(b.width_m / 2.0 + ocw_world::bridges::KERB_M) + 1.5;
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in &b.points {
        for (k, v) in [f64::from(p[0]), f64::from(p[2])].into_iter().enumerate() {
            lo[k] = lo[k].min(v - r);
            hi[k] = hi[k].max(v + r);
        }
    }
    if !(lo[0] <= hi[0] && lo[1] <= hi[1]) {
        return Default::default();
    }
    pj.passages.ways_in(g, pkg.look.tunnels.as_ref(), lo, hi)
}

/// `b` as drawn: settled under the road surfaces on it, no pier or
/// abutment in a way under it
/// ([`off_the_ways`](ocw_world::bridge_clip::off_the_ways)), its deck
/// thinned over the ways.
pub fn drawn_bridge(
    pkg: &WorldPackage,
    pj: Option<&crate::junction_mesh::PackageJunctions>,
    b: &Bridge,
    surfaces: &crate::carriageways::Carriageways,
    own: &[u32],
) -> Option<Bridge> {
    let s = settled_deck(b, surfaces, own);
    let c = pj.zip(pkg.graph.as_deref()).and_then(|(pj, g)| {
        let b = s.as_ref().unwrap_or(b);
        let ways = ways_under(pkg, pj, b);
        let own = |e: u32| g.edges[e as usize].id == b.edge;
        let off = ocw_world::bridge_clip::off_the_ways(b, &ways, &own);
        cleared_deck(off.as_ref().unwrap_or(b), &ways).or(off)
    });
    c.or(s)
}

/// A railing keeps this far from a road surface on the deck beyond its
/// thickness (m; as the builder's `bridge_clip::RAIL_CLEAR_M`).
const RAIL_CLEAR_M: f32 = 0.3;
/// The railings are tested every this many metres along the deck.
const RAIL_STEP_M: f32 = 0.25;

/// The meshes of tile `key`'s own bridges (`own`) as drawn: each deck
/// settled under the road surfaces on it ([`settled_deck`]) and clear of
/// the ways under it ([`cleared_deck`]).
pub fn tile_bridge_arrays(
    pkg: &WorldPackage,
    pj: Option<&crate::junction_mesh::PackageJunctions>,
    key: TileKey,
    own: &[&Bridge],
) -> MeshArrays {
    let strips = strips_around(pkg, key);
    let surfaces = match (pj, pkg.graph.as_deref()) {
        (Some(pj), Some(g)) if !own.is_empty() => deck_surfaces(g, pj, key, &strips, own),
        _ => Default::default(),
    };
    let settled: Vec<Option<Bridge>> = own
        .iter()
        .map(|b| drawn_bridge(pkg, pj, b, &surfaces, &own_strips(b, &strips)))
        .collect();
    let near = bridges_near(pkg, key);
    let drawn: Vec<(&Bridge, [f32; 3])> = own
        .iter()
        .zip(&settled)
        .map(|(b, s)| {
            let paint = bridge_look::paint(bridge_look::paint_seed(b, &near));
            (s.as_ref().unwrap_or(b), paint)
        })
        .collect();
    bridge_arrays(&drawn)
}

/// The road strips of tile `key` and its eight neighbours.
pub fn strips_around(pkg: &WorldPackage, key: TileKey) -> Vec<&ocw_world::package::RoadStrip> {
    let mut out = Vec::new();
    for dz in -1..=1 {
        for dx in -1..=1 {
            if let Some(t) = pkg.tiles.get(&TileKey {
                x: key.x + dx,
                z: key.z + dz,
            }) {
                out.extend(t.roads.iter());
            }
        }
    }
    out
}

/// The bridges tile `key` draws: those of its tile whose middle lies in
/// it (and that `keep` keeps).
pub fn own_bridges<'a>(
    pkg: &'a WorldPackage,
    key: TileKey,
    keep: crate::package::Keep<'_>,
) -> Vec<&'a Bridge> {
    let size = f64::from(pkg.tile_size_m);
    pkg.bridges
        .as_ref()
        .and_then(|t| t.get(&key))
        .map(|v| {
            v.iter()
                .filter(|b| {
                    let (mid, _) = b.at(b.length_m() / 2.0);
                    let mid = [f64::from(mid[0]), f64::from(mid[2])];
                    TileKey::containing(mid, size) == key && keep.is_none_or(|f| f(mid))
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::bridges::{BridgeMaterial, BridgeSource, BridgeStructure, Pier, Railing};
    use ocw_world::graph::EdgeId;

    fn bridge(material: BridgeMaterial) -> Bridge {
        Bridge {
            edge: EdgeId(1),
            osm_way: 1,
            structure: BridgeStructure::Beam,
            material,
            source: BridgeSource::Tagged,
            railing: Railing::Parapet,
            width_m: 6.0,
            deck_m: 0.8,
            points: vec![[0.0, 10.0, 0.0], [20.0, 10.0, 0.0], [40.0, 10.0, 0.0]],
            abutment_foot_y: [5.0, 5.0],
            piers: vec![Pier {
                along_m: 20.0,
                foot_y: 0.0,
            }],
            arches: vec![],
            rails: None,
            sides: Default::default(),
        }
    }

    /// Decision 2026-12-23 (a way under a road stays open): a deck 0.8 m
    /// thick over a street 5 m below gets thinner so that the street keeps
    /// its 4.5 m; over one with room it stays, over one lower than its
    /// headroom it keeps the least thickness.
    #[test]
    fn a_deck_leaves_the_way_under_it_its_headroom() {
        use ocw_world::bridges::DECK_TOP_BELOW_M;
        use ocw_world::junction::fixtures::{Road, graph};
        let b = bridge(BridgeMaterial::Concrete);
        let under = |y: f64| {
            let v = [[20.0, -30.0], [20.0, 30.0]];
            let street = Road::straight(
                &v,
                0,
                1,
                ocw_world::graph::RoadClass::Residential,
                5.0,
                move |_| y,
            );
            let g = graph(&v, vec![street]);
            let ways = ocw_world::passages::LowerWays::new(
                &g,
                &g.adjacency(),
                None,
                Default::default(),
                [0],
                [-50.0; 2],
                [50.0; 2],
            );
            cleared_deck(&b, &ways).map(|c| c.deck_m)
        };
        let top = 10.0 - f64::from(DECK_TOP_BELOW_M);
        let d = under(top - 5.0).expect("thinner");
        assert!((d - 0.5).abs() < 0.01, "{d}");
        assert_eq!(under(top - 6.0), None);
        let d = under(top - 4.0).expect("thinnest");
        assert!(
            (f64::from(d) - ocw_world::passages::DECK_MIN_M).abs() < 1e-3,
            "{d}"
        );
        // A road lying on the deck passes over nothing.
        assert_eq!(under(10.0), None);
    }

    /// Decision 2026-12-23: a pier or an abutment standing in the lane of a
    /// way under the bridge is not drawn (111 places in Tenerife's
    /// published world, most of them on the motorway); one beside it, on
    /// the bridge's own road or under arches stays.
    #[test]
    fn no_pier_or_abutment_stands_in_the_way_under_a_bridge() {
        use ocw_world::bridge_clip::off_the_ways;
        use ocw_world::graph::RoadClass;
        use ocw_world::junction::fixtures::{Road, graph};
        let b = bridge(BridgeMaterial::Concrete);
        let with = |x: f64, y: f64, own: bool, b: &Bridge| {
            let v = [[x, -30.0], [x, 30.0]];
            let g = graph(
                &v,
                vec![Road::straight(&v, 0, 1, RoadClass::Trunk, 7.5, move |_| y)],
            );
            let ways = ocw_world::passages::LowerWays::new(
                &g,
                &g.adjacency(),
                None,
                Default::default(),
                [0],
                [-50.0; 2],
                [50.0; 2],
            );
            off_the_ways(b, &ways, &|_| own)
        };
        // The pier at 20 m, its foot at 0.
        let c = with(22.0, 0.5, false, &b).expect("the pier goes");
        assert!(c.piers.is_empty() && c.abutment_foot_y == b.abutment_foot_y);
        assert_eq!(with(22.0, 0.5, true, &b), None);
        assert_eq!(with(28.0, -1.0, false, &b), None);
        // The abutment at the start, its foot at 5.
        let c = with(3.0, 5.2, false, &b).expect("the abutment goes");
        assert!(c.abutment_foot_y[0] > 10.0 && c.abutment_foot_y[1] == 5.0);
        assert_eq!(c.piers, b.piers);
        // Its foot on the ground 3 m above the way: it hung in the opening
        // (found by the check in all four regions).
        let c = with(3.0, 2.0, false, &b).expect("the abutment goes");
        assert!(c.abutment_foot_y[0] > 10.0);
        // Over the way's headroom it stays.
        assert_eq!(with(3.0, -1.0, false, &b), None);
        // Under arches the pier stays.
        let arched = Bridge {
            arches: vec![ocw_world::bridges::Arch {
                from_m: 0.0,
                to_m: 20.0,
                spring_y: 2.0,
                crown_y: 8.0,
            }],
            ..b.clone()
        };
        assert_eq!(with(22.0, 0.5, false, &arched), None);
    }

    /// Decision 2026-12-21 (no concrete on a road surface): a deck drawn
    /// 0.8 m above its own road (the profile reconciled lower than the
    /// deck) settles 5 cm under the road; another road 0.8 m under it
    /// passes under the bridge and leaves it.
    #[test]
    fn a_deck_settles_onto_its_own_road_not_onto_a_road_under_it() {
        let b = bridge(BridgeMaterial::Concrete);
        let strip = |pts: Vec<[f32; 3]>| {
            use ocw_world::graph::RoadClass;
            use ocw_world::package::RoadStrip;
            use ocw_world::{RoadDress, RoadLit, RoadSurface};
            RoadStrip {
                class: RoadClass::Secondary,
                width_m: 6.0,
                points: pts,
                surface: RoadSurface::of_class(RoadClass::Secondary),
                dress: RoadDress::of_class(RoadClass::Secondary, 6.0),
                lit: RoadLit::Unknown,
                condition: Default::default(),
            }
        };
        let own_road = strip((0..=8).map(|k| [5.0 * k as f32, 9.2, 0.0]).collect());
        let under = strip(
            (0..=8)
                .map(|k| [20.0, 9.2, -20.0 + 5.0 * k as f32])
                .collect(),
        );
        let strips = [&own_road, &under];
        let mut surfaces = crate::carriageways::Carriageways::default();
        for (k, s) in strips.iter().enumerate() {
            let edges: Vec<[bevy::math::Vec3; 2]> = s
                .points
                .windows(2)
                .flat_map(|w| {
                    let d = Vec2::new(w[1][0] - w[0][0], w[1][2] - w[0][2]).normalize();
                    let r = bevy::math::Vec3::new(-d.y, 0.0, d.x) * 3.0;
                    let lift = bevy::math::Vec3::Y * crate::ROAD_SURFACE_LIFT_M;
                    [w[0], w[1]].map(|p| {
                        let p = bevy::math::Vec3::from(p) + lift;
                        [p - r, p + r]
                    })
                })
                .collect();
            surfaces.add_edges(&edges, STRIP_OWNER + k as u32);
        }
        let own = own_strips(&b, &strips);
        assert_eq!(own, vec![STRIP_OWNER], "only the road along the deck");
        // Without knowing its own road the deck stays 0.8 m up.
        assert!(settled_deck(&b, &surfaces, &[]).is_none());
        let s = settled_deck(&b, &surfaces, &own).expect("settled");
        for p in &s.points {
            let top = p[1] - ocw_world::bridges::DECK_TOP_BELOW_M;
            let want = 9.2 + crate::ROAD_SURFACE_LIFT_M - DECK_UNDER_SURFACE_M;
            assert!((top - want).abs() < 1e-3, "{p:?}: top {top}, want {want}");
        }
        // Under a road drawn at its own height it keeps the same room: the
        // road's end slopes down to a bigger way's surface.
        let deck_y = b.points[0][1];
        let level = strip((0..=8).map(|k| [5.0 * k as f32, deck_y, 0.0]).collect());
        let mut surfaces = crate::carriageways::Carriageways::default();
        let edges: Vec<[bevy::math::Vec3; 2]> = level
            .points
            .iter()
            .map(|p| {
                let p =
                    bevy::math::Vec3::from(*p) + bevy::math::Vec3::Y * crate::ROAD_SURFACE_LIFT_M;
                let r = bevy::math::Vec3::new(0.0, 0.0, 3.0);
                [p - r, p + r]
            })
            .collect();
        surfaces.add_edges(&edges, STRIP_OWNER);
        let s = settled_deck(&b, &surfaces, &own).expect("settled");
        for p in &s.points {
            let top = p[1] - ocw_world::bridges::DECK_TOP_BELOW_M;
            let want = deck_y + crate::ROAD_SURFACE_LIFT_M - DECK_UNDER_SURFACE_M;
            assert!((top - want).abs() < 1e-3, "{p:?}: top {top}, want {want}");
        }
    }

    /// One point of a deck that has to go down takes the ones round it with
    /// it: no wave in the railing (footbridges near Steg, 2026-12-29).
    #[test]
    fn a_deck_settles_without_a_wave() {
        let from: Vec<[f32; 3]> = (0..41).map(|k| [0.5 * k as f32, 10.0, 0.0]).collect();
        let mut to = from.clone();
        to[20][1] -= 0.15;
        let hard = to.clone();
        evened(&from, &mut to);
        let bend = |v: &[[f32; 3]]| {
            let all = v
                .windows(3)
                .map(|w| (w[0][1] - 2.0 * w[1][1] + w[2][1]).abs());
            all.fold(0.0, f32::max)
        };
        assert!(to.iter().zip(&hard).all(|(a, b)| a[1] <= b[1] + 1e-5));
        assert!(bend(&to) < 0.25 * bend(&hard), "{}", bend(&to));
        assert_eq!((to[0], to[40]), (from[0], from[40]));
        // A deck that goes down as a whole stays as it was, and a deep place
        // pulls nothing down by more than a hand's breadth.
        let mut all: Vec<[f32; 3]> = from.iter().map(|p| [p[0], 9.2, p[2]]).collect();
        evened(&from, &mut all);
        assert!(all.iter().all(|p| (p[1] - 9.2).abs() < 1e-5));
        let mut deep = from.clone();
        deep[20][1] = 9.1;
        evened(&from, &mut deep);
        assert!((deep[19][1] - 10.0).abs() < EVEN_DOWN_M + 1e-4);
    }

    /// A square on a deck cuts the barrier in the strip beside another way
    /// as it cuts the railings, and neither leaves a stub.
    #[test]
    fn a_surface_on_a_deck_cuts_the_barrier_beside_another_way() {
        use ocw_world::bridges::{BridgeSides, StripBarrier};
        let strip = |to: f32| Bridge {
            sides: BridgeSides {
                barriers: vec![StripBarrier {
                    side: 1,
                    railing: Railing::Rail,
                    pts: vec![[0.0, 3.2], [to, 3.2]],
                }],
                reach: Default::default(),
            },
            ..bridge(BridgeMaterial::Concrete)
        };
        // A surface over the whole deck's width from 18 to 30 m.
        let mut surfaces = crate::carriageways::Carriageways::default();
        let row = |x: f32| [-5.0, 5.0].map(|z| bevy::math::Vec3::new(x, 10.0, z));
        surfaces.add_edges(&[row(18.0), row(24.0), row(30.0)], 0);
        let s = settled_deck(&strip(40.0), &surfaces, &[]).expect("settled");
        let runs = |side: usize| -> Vec<[f32; 2]> {
            let b = s.barriers(side);
            b.iter().map(|r| [r.from_m(), r.to_m()]).collect()
        };
        for side in 0..2 {
            let [a, b] = runs(side)[..] else {
                panic!("{side}: {:?}", runs(side));
            };
            assert!(a[0] == 0.0 && (17.0..18.01).contains(&a[1]), "{a:?}");
            assert!((29.99..31.0).contains(&b[0]) && b[1] == 40.0, "{b:?}");
        }
        assert_eq!(s.barriers(1)[0].railing, Railing::Rail);
        // What is left of a barrier ending 1.5 m behind it is none.
        let s = settled_deck(&strip(31.7), &surfaces, &[]).expect("settled");
        assert_eq!(s.barriers(1).len(), 1);
    }

    const PAINT: [f32; 3] = [0.1, 0.2, 0.15];

    /// Every vertex reaches the renderer with its coordinates, its
    /// material's code and its colour (realism plan TX2b) – for every
    /// structure, material and railing; the codes and colours pack into 4
    /// and 8 bytes.
    #[test]
    fn every_bridge_vertex_has_its_coordinates_code_and_colour() {
        for &structure in BridgeStructure::ALL {
            for &material in BridgeMaterial::ALL {
                for &railing in Railing::ALL {
                    let b = Bridge {
                        structure,
                        railing,
                        ..bridge(material)
                    };
                    let (g, m) = (bridge_mesh(&b), bridge_arrays(&[(&b, PAINT)]));
                    let n = g.positions.len();
                    assert_eq!((m.positions.len(), m.normals.len()), (n, n));
                    assert_eq!((m.colors.len(), m.uvs.len(), m.uvs_b.len()), (n, n, n));
                    for i in 0..n {
                        let f = bridge_look::finish(g.pieces[i], material);
                        // The mesh's own metres, turned or shifted at most.
                        let [u, v] = g.uvs[i];
                        let at = m.uvs[i];
                        assert!(
                            at == [u, v]
                                || at == [v, u]
                                || at == [u, v + bridge_look::CONCRETE_FOOT_M]
                        );
                        let code = f32::from(bridge_look::code(g.pieces[i], f));
                        let edge = bridge_look::edge_cm(&g, i, f);
                        assert_eq!(m.uvs_b[i], [code, edge]);
                        let [r, gr, bl, a] = m.colors[i];
                        assert_eq!(
                            [r, gr, bl],
                            bridge_look::colour(g.pieces[i], material, PAINT)
                        );
                        assert!(a == 0.0 || a == 1.0);
                    }
                    assert!(crate::package::pack_codes(&m.uvs_b).is_some());
                    assert!(crate::package::pack_colors(&m.colors).is_some());
                    // 12 + 8 + 8 + 8 + 4 bytes a vertex.
                    let stride = m.mesh().get_mesh_vertex_buffer_layout(
                        &mut bevy::mesh::MeshVertexBufferLayouts::default(),
                    );
                    assert_eq!(stride.0.layout().array_stride, 40);
                }
            }
        }
    }

    #[test]
    fn a_tiles_bridges_share_one_mesh() {
        let (a, b) = (bridge(BridgeMaterial::Stone), bridge(BridgeMaterial::Steel));
        let m = bridge_arrays(&[(&a, PAINT), (&b, PAINT)]);
        assert!(m.indices.iter().all(|&i| (i as usize) < m.positions.len()));
        // The second bridge's indices are offset past the first's vertices.
        let one = bridge_arrays(&[(&a, PAINT)]);
        assert_eq!(m.indices.len(), 2 * one.indices.len());
        assert_eq!(m.uvs[..one.uvs.len()], one.uvs[..]);
        // Every triangle of the mesh once, the deck's top and underside
        // after what hides them.
        let g = bridge_mesh(&a);
        let sorted = |i: &[u32]| {
            let mut t = i.as_chunks::<3>().0.to_vec();
            t.sort_unstable();
            t
        };
        assert_eq!(sorted(&one.indices), sorted(&g.indices));
        let hidden = |t: &[u32; 3]| {
            let piece = g.pieces[t[0] as usize];
            matches!(piece, BridgePiece::DeckTop | BridgePiece::Underside)
        };
        let triangles = one.indices.as_chunks::<3>().0;
        let order: Vec<bool> = triangles.iter().map(hidden).collect();
        assert!(order.is_sorted() && order.contains(&true) && order.contains(&false));
    }

    /// The shader knows the codes; it takes no texture of its own (WebGL 2:
    /// 16 a shader, the houses' material is under it).
    #[test]
    fn the_shader_knows_the_codes_and_binds_nothing_more() {
        use bridge_look::{BEAM, EDGE, Finish, STRUCTURE};
        use ocw_world::looks::house_style::Layer;
        let wesl = include_str!("structure.wesl");
        for (name, n) in [
            ("STRUCTURE", STRUCTURE / 256),
            ("BEAM", BEAM / 256),
            ("EDGE", EDGE / 256),
            ("PAINTED", Finish::PAINTED),
            ("GALVANISED", Finish::GALVANISED),
            ("TIMBER", Layer::Timber as u16),
            ("STONE", Layer::Stone as u16),
            ("CONCRETE", Layer::Concrete as u16),
        ] {
            assert!(
                wesl.contains(&format!("const {name}: u32 = {n}u;")),
                "{name}"
            );
        }
        // The steels' numbers are no layer of the library.
        assert!(usize::from(Finish::GALVANISED) >= ocw_world::looks::house_style::LAYERS);
        assert!(!wesl.contains("@binding") && !wesl.contains("texture"));
        let house = include_str!("building.wesl");
        // The look, two texture arrays and their sampler.
        assert_eq!(house.matches("@binding(").count(), 4);
        assert_eq!(house.matches("texture_2d_array<f32>").count(), 2);
    }

    /// The Black Forest's start of 2026-12-23: a tile with one bridge made
    /// the junction surfaces of its nine tiles. Only those that reach the
    /// bridge are made, and they are all there.
    #[test]
    fn a_bridge_asks_for_the_junction_surfaces_near_it_only() {
        use ocw_world::junction::section::{FLAG_SETTLED, JunctionIndex};
        use ocw_world::junction::{JunctionSet, fixtures};
        let g = fixtures::crossing([0.05, -0.04, 0.10, 0.0]);
        let index = JunctionIndex::of_set(&g, &JunctionSet::new(&g), FLAG_SETTLED);
        let index = std::sync::Arc::new(index);
        let surfaces = |x: f32| {
            let mut pj = crate::junction_mesh::PackageJunctions::of_graph(&g, 1000.0);
            pj.set = JunctionSet::with_index(&g, Some(index.clone()));
            let mut b = bridge(BridgeMaterial::Stone);
            for (k, p) in b.points.iter_mut().enumerate() {
                *p = [x + 5.0 * k as f32, 0.0, 0.0];
            }
            let out = deck_surfaces(&g, &pj, TileKey { x: 0, z: 0 }, &[], &[&b]);
            (out.is_empty(), pj.set.made())
        };
        // (The roads' four ends are asked for: they have no surface.)
        assert_eq!(surfaces(60.0), (true, 4), "60 m from the crossing");
        assert_eq!(surfaces(-2.0), (false, 5), "on it");
        // The box known without the surface is the surface's.
        let set = JunctionSet::with_index(&g, Some(index.clone()));
        let [lo, hi] = set.stored_box(&g, 0).expect("stored");
        assert_eq!(set.made(), 0);
        let p = set.own_patch(&g, 0).expect("a surface");
        for k in 0..2 {
            assert!((lo[k] - p.min[k]).abs() < 0.01, "{lo:?} {:?}", p.min);
            assert!((hi[k] - p.max[k]).abs() < 0.01, "{hi:?} {:?}", p.max);
        }
    }

    #[test]
    fn strip_points_on_the_deck_are_found() {
        let a = bridge(BridgeMaterial::Concrete);
        assert!(on_deck(&[&a], [10.0, 10.0, 2.0]));
        assert!(!on_deck(&[&a], [10.0, 10.0, 6.0]), "beside the deck");
        assert!(!on_deck(&[&a], [10.0, 4.0, 0.0]), "a road under the bridge");
        assert!(!on_deck(&[], [10.0, 10.0, 0.0]));
    }
}
