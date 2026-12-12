//! Barriers outside the kerb (spec 4.8.10 W2c (5), R10): the OSM fences,
//! walls, hedges and guard rails of section `OBST` are cut back where they
//! run over a drawn carriageway, kerb or sidewalk – they stop at the
//! sidewalk's outer edge, or at the kerb or the carriageway's edge where
//! there is no sidewalk, and never stand on the road or through a sidewalk
//! corner (like I1 for the plants).
//!
//! The ground they are cut against is the occupancy map's road layer as
//! both apps draw it: every tile's strips, junction surfaces and places
//! meshed by the renderer and tagged ([`crate::road_rules::tile_roads`]),
//! the same index the I23 detector (`occupancy.barrier_on_road`,
//! `.barrier_on_sidewalk`, [`crate::road_rules::barriers`]) probes. A drawn
//! piece counts where it lies within [`BARRIER_DY_M`] of the barrier's
//! foot (a fence beside a viaduct or under a bridge is not cut).
//!
//! The world builder cuts every package after its junctions are stored
//! (`world-builder package`, `obstacles`, and `barriers` for an existing
//! package); the apps draw and collide with the lines as stored.

use bevy::math::Vec2;
use ocw_world::obstacles::LineObstacle;

use crate::road_mesh::Kind;
use crate::road_rules::{BARRIER_DY_M, Near, is_barrier};

/// The line is sampled this often (m).
pub const SAMPLE_M: f32 = 0.25;
/// A cut end keeps this far off the drawn surface (m).
pub const CLEAR_M: f32 = 0.05;
/// Pieces shorter than this are left out (m; as the build's own cut of the
/// carriageways, `ocw_worldgen::obstacles::cut_line`).
pub const PIECE_MIN_M: f32 = 0.3;

/// What a barrier's foot at `p` (ground height `y`) stands on: `Some(true)`
/// a carriageway (strip, junction surface or place), `Some(false)` a
/// sidewalk or kerb, `None` neither.
pub fn blocked_at(near: &Near<'_>, p: [f32; 2], y: f32) -> Option<bool> {
    let mut on: Option<bool> = None;
    near.each_at(Vec2::from(p), |t, h| {
        if (h - y).abs() > BARRIER_DY_M {
            return;
        }
        if t.kind == Kind::Surface as u8 {
            on = Some(true);
        } else if (t.kind == Kind::Sidewalk as u8 || t.kind == Kind::Kerb as u8) && on.is_none() {
            on = Some(false);
        }
    });
    on
}

/// Whether a foot at `p` is on a drawn carriageway, kerb or sidewalk
/// (unknown ground: free).
fn blocked(near: &Near<'_>, ground: &dyn Fn(f32, f32) -> Option<f32>, p: Vec2) -> bool {
    ground(p.x, p.y).is_some_and(|y| blocked_at(near, p.to_array(), y).is_some())
}

fn length(piece: &[Vec2]) -> f32 {
    piece.windows(2).map(|w| w[0].distance(w[1])).sum()
}

/// Cuts a barrier's polyline `points` (x, z) where it runs over a drawn
/// road or sidewalk: the pieces that stay off, each at least
/// [`PIECE_MIN_M`] long, their cut ends found to a millimetre and kept
/// [`CLEAR_M`] off the surface; the line's own vertices are kept.
pub fn cut_line(
    near: &Near<'_>,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
    points: &[[f32; 2]],
) -> Vec<Vec<[f32; 2]>> {
    let mut out: Vec<Vec<Vec2>> = Vec::new();
    let mut cur: Vec<Vec2> = Vec::new();
    let flush = |cur: &mut Vec<Vec2>, out: &mut Vec<Vec<Vec2>>| {
        if cur.len() >= 2 && length(cur) >= PIECE_MIN_M {
            out.push(std::mem::take(cur));
        } else {
            cur.clear();
        }
    };
    // The boundary between a free point `f` and a blocked one `b`, pulled
    // back [`CLEAR_M`] towards `f` (not past it).
    let edge = |f: Vec2, b: Vec2| -> Vec2 {
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..10 {
            let mid = 0.5 * (lo + hi);
            if blocked(near, ground, f.lerp(b, mid)) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        let len = f.distance(b).max(1e-6);
        f.lerp(b, (lo - CLEAR_M / len).max(0.0))
    };
    let Some(first) = points.first() else {
        return Vec::new();
    };
    let mut prev = Vec2::from(*first);
    let mut prev_blocked = blocked(near, ground, prev);
    if !prev_blocked {
        cur.push(prev);
    }
    for w in points.windows(2) {
        let (a, b) = (Vec2::from(w[0]), Vec2::from(w[1]));
        let steps = (a.distance(b) / SAMPLE_M).ceil().max(1.0) as usize;
        for k in 1..=steps {
            let q = a.lerp(b, k as f32 / steps as f32);
            let q_blocked = blocked(near, ground, q);
            match (prev_blocked, q_blocked) {
                (false, true) => {
                    cur.push(edge(prev, q));
                    flush(&mut cur, &mut out);
                }
                (true, false) => {
                    cur.push(edge(q, prev));
                    if k == steps {
                        cur.push(q);
                    }
                }
                // Only the line's own vertices (collinear samples merge).
                (false, false) if k == steps => cur.push(q),
                _ => {}
            }
            prev = q;
            prev_blocked = q_blocked;
        }
    }
    flush(&mut cur, &mut out);
    out.into_iter()
        .map(|p| {
            let mut v: Vec<[f32; 2]> = p.into_iter().map(|q| q.to_array()).collect();
            v.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-4);
            v
        })
        .filter(|v| v.len() >= 2)
        .collect()
}

/// What a cut did.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BarrierCut {
    /// Barrier lines looked at.
    pub lines: usize,
    /// Lines that were cut (or left out whole).
    pub cut: usize,
    /// Lines wholly on the road or a sidewalk, left out.
    pub removed: usize,
    /// Barrier length before and after (m).
    pub before_m: f64,
    pub after_m: f64,
}

impl BarrierCut {
    pub fn add(&mut self, o: &BarrierCut) {
        self.lines += o.lines;
        self.cut += o.cut;
        self.removed += o.removed;
        self.before_m += o.before_m;
        self.after_m += o.after_m;
    }

    /// One line for the build log.
    pub fn summary(&self) -> String {
        format!(
            "barriers cut at the kerb (OBST, W2c (5)): {} of {} fence / wall / hedge / guard-rail lines cut, {} left out whole; {:.0} m of {:.0} m off the roads and sidewalks",
            self.cut,
            self.lines,
            self.removed,
            self.before_m - self.after_m,
            self.before_m
        )
    }
}

/// Cuts the barrier lines of one tile (`lines`) against the drawn roads
/// `near` (the tile and its neighbours); other lines stay as they are.
pub fn cut_lines(
    near: &Near<'_>,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
    lines: &[LineObstacle],
) -> (Vec<LineObstacle>, BarrierCut) {
    let mut st = BarrierCut::default();
    let mut out = Vec::with_capacity(lines.len());
    for l in lines {
        if !is_barrier(l.kind) || l.points.len() < 2 {
            out.push(l.clone());
            continue;
        }
        st.lines += 1;
        let pts: Vec<Vec2> = l.points.iter().map(|p| Vec2::from(*p)).collect();
        let before = length(&pts);
        st.before_m += f64::from(before);
        let pieces = cut_line(near, ground, &l.points);
        let after: f32 = pieces
            .iter()
            .map(|p| length(&p.iter().map(|q| Vec2::from(*q)).collect::<Vec<_>>()))
            .sum();
        st.after_m += f64::from(after);
        if pieces.is_empty() {
            st.removed += 1;
        }
        if pieces.len() != 1 || (before - after).abs() > 1e-3 {
            st.cut += 1;
        }
        for p in pieces {
            out.push(LineObstacle {
                points: p,
                ..l.clone()
            });
        }
    }
    (out, st)
}

/// Cuts every barrier line of `pkg` (section `OBST`) against its roads as
/// both apps draw them; tiles are meshed and cut on all cores, the result
/// does not depend on their number.
#[cfg(not(target_arch = "wasm32"))]
pub fn cut_package(pkg: &mut ocw_world::WorldPackage) -> BarrierCut {
    cut_package_across(pkg, &[])
}

/// [`cut_package`] with the roads of the packages of the neighbouring UTM
/// zones too (spec 4.8.10 W2c (6)): near the border a barrier is cut
/// against the other zone's roads as drawn there, converted into this
/// package's frame through latitude / longitude.
#[cfg(not(target_arch = "wasm32"))]
pub fn cut_package_across(
    pkg: &mut ocw_world::WorldPackage,
    across: &[&ocw_world::WorldPackage],
) -> BarrierCut {
    use crate::junction_mesh::PackageJunctions;
    use crate::road_rules::tile_roads;
    use ocw_world::TileKey;
    use std::collections::HashMap;

    let Some(obst) = pkg.obstacles.as_ref() else {
        return BarrierCut::default();
    };
    let keys: Vec<TileKey> = obst
        .tiles
        .iter()
        .filter(|(_, t)| t.lines.iter().any(|l| is_barrier(l.kind)))
        .map(|(k, _)| *k)
        .collect();
    if keys.is_empty() {
        return BarrierCut::default();
    }
    let pj = PackageJunctions::new(pkg);
    let around = |k: TileKey| {
        (-1..=1).flat_map(move |dz| {
            (-1..=1).map(move |dx| TileKey {
                x: k.x + dx,
                z: k.z + dz,
            })
        })
    };
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let p: &ocw_world::WorldPackage = pkg;
    let ground = |x: f32, z: f32| {
        p.surface_height(f64::from(x), f64::from(z))
            .map(|h| h as f32)
    };
    // Row by row (each row's tiles and their neighbours meshed once).
    let mut rows: std::collections::BTreeMap<i32, Vec<TileKey>> = Default::default();
    for k in &keys {
        rows.entry(k.z).or_default().push(*k);
    }
    let others: Vec<crate::road_rules::Tagged> = across
        .iter()
        .map(|b| crate::road_rules::across_roads(p, b, &keys))
        .filter(|t| !t.is_empty())
        .collect();
    let mut meshed: HashMap<TileKey, crate::road_rules::TileRoads> = HashMap::new();
    let mut results: Vec<(TileKey, Vec<LineObstacle>, BarrierCut)> = Vec::new();
    for (&z, row) in &rows {
        meshed.retain(|k, _| k.z >= z - 1);
        let mut need: Vec<TileKey> = row
            .iter()
            .flat_map(|k| around(*k))
            .filter(|k| !meshed.contains_key(k) && p.tiles.contains_key(k))
            .collect();
        need.sort_by_key(|k| (k.z, k.x));
        need.dedup();
        for (k, m) in on_cores(&need, workers, |k| (*k, tile_roads(p, pj.as_ref(), *k))) {
            meshed.insert(k, m);
        }
        let cut = |k: &TileKey| {
            let near = Near(
                around(*k)
                    .filter_map(|n| meshed.get(&n).map(|t| &t.index))
                    .chain(others.iter())
                    .collect(),
            );
            let (lines, st) = cut_lines(&near, &ground, &obst.tiles[k].lines);
            (*k, lines, st)
        };
        results.extend(on_cores(row, workers, cut));
    }
    let mut total = BarrierCut::default();
    let obst = pkg.obstacles.as_mut().expect("checked above");
    for (k, lines, st) in results {
        total.add(&st);
        if let Some(t) = obst.tiles.get_mut(&k) {
            t.lines = lines;
        }
    }
    total
}

/// Runs `f` on every item on up to `workers` threads, results in order.
#[cfg(not(target_arch = "wasm32"))]
fn on_cores<T: Sync, R: Send>(items: &[T], workers: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if items.len() < 2 || workers < 2 {
        return items.iter().map(f).collect();
    }
    let chunk = items.len().div_ceil(workers);
    std::thread::scope(|s| {
        let hs: Vec<_> = items
            .chunks(chunk)
            .map(|c| s.spawn(|| c.iter().map(&f).collect::<Vec<R>>()))
            .collect();
        hs.into_iter()
            .flat_map(|h| h.join().expect("barrier cut worker"))
            .collect()
    })
}
