//! I24 `road.sliver` (spec 4.8.10 R11, W2c (2)): ground narrower than
//! [`SLIVER_M`] between drawn road surfaces.
//!
//! The tile is rasterised from above on a [`STEP_M`] grid in blocks of
//! [`BLOCK_M`] (only blocks with road triangles in them): a cell is road
//! where a carriageway, kerb, sidewalk or crossing triangle covers its
//! centre (a shoulder or a wall is ground). Along rows, columns and both
//! diagonals every run of ground cells shorter than [`SLIVER_M`] with road
//! on both ends – the two ends within [`super::ON_DY_M`] of each other in
//! height (roads at different heights get a bank or wall, W4b) – is a
//! sliver run. Connected sliver cells (8-neighbours) make one place: its
//! area (m²), its narrowest run (m) and the two pieces on either side.
//! A painted island is paved (its cells are road), so it is no sliver.

use std::collections::HashMap;

use bevy::math::{Vec2, Vec3};

use super::{AREA_MIN_M2, Ctx, Hit, ON_DY_M, RuleFinding, STEP_M, Who};
use crate::road_holes::tri_at;
use crate::road_mesh::Kind;

/// Ground narrower than this between two drawn road surfaces is a sliver
/// (m; R11).
pub const SLIVER_M: f32 = 1.0;
/// The tile is rasterised in blocks this wide (m).
pub const BLOCK_M: f32 = 50.0;

/// A raster cell: the top drawn road height there and who drew it.
#[derive(Clone, Copy)]
struct Cell {
    h: f32,
    who: Who,
}

/// Whether a triangle of kind `k` is road surface (not ground).
fn is_road_kind(k: u8) -> bool {
    k == Kind::Surface as u8
        || k == Kind::Kerb as u8
        || k == Kind::Sidewalk as u8
        || k == Kind::Crossing as u8
}

/// One sliver cell: its global grid index, the run's width, the pieces on
/// both ends and their height.
#[derive(Clone, Copy)]
struct SliverCell {
    width: f32,
    a: Who,
    b: Who,
    h: f32,
}

/// I24 on tile `c.key` (bounds `lo` .. `lo + size`): places of ground
/// narrower than [`SLIVER_M`] between drawn road surfaces.
pub fn slivers(c: &Ctx<'_>, lo: Vec2, size: f32, out: &mut Vec<RuleFinding>) {
    let n_block = (size / BLOCK_M).ceil() as i32;
    // The margin each block reaches past its core (cells): a run of up to
    // SLIVER_M through the core's edge sees both its ends.
    let margin = (SLIVER_M / STEP_M).ceil() as i32 + 1;
    let core = (BLOCK_M / STEP_M).round() as i32;
    let side = core + 2 * margin;
    let mut found: HashMap<(i32, i32), SliverCell> = HashMap::new();
    let mut grid: Vec<Option<Cell>> = vec![None; (side * side) as usize];
    for bz in 0..n_block {
        for bx in 0..n_block {
            // Cell (0, 0) of the block: global index g0.
            let g0 = (
                (lo.x / STEP_M).round() as i32 + bx * core - margin,
                (lo.y / STEP_M).round() as i32 + bz * core - margin,
            );
            let at = |i: i32, j: i32| {
                Vec2::new(
                    (g0.0 + i) as f32 * STEP_M + 0.5 * STEP_M,
                    (g0.1 + j) as f32 * STEP_M + 0.5 * STEP_M,
                )
            };
            let (b_lo, b_hi) = (at(0, 0), at(side - 1, side - 1));
            grid.iter_mut().for_each(|g| *g = None);
            let mut any = false;
            c.near.tris_in(b_lo, b_hi, |t| {
                if !is_road_kind(t.kind) {
                    return;
                }
                let (mn, mx) = (
                    t.v[0].min(t.v[1]).min(t.v[2]),
                    t.v[0].max(t.v[1]).max(t.v[2]),
                );
                let ci =
                    |v: f32, g: i32| ((v / STEP_M - 0.5).floor() as i32 - g).clamp(0, side - 1);
                let (i0, i1) = (ci(mn.x, g0.0), ci(mx.x + STEP_M, g0.0));
                let (j0, j1) = (ci(mn.z, g0.1), ci(mx.z + STEP_M, g0.1));
                for j in j0..=j1 {
                    for i in i0..=i1 {
                        let p = at(i, j);
                        if let Some((h, _)) = tri_at(&t.v, p) {
                            let g = &mut grid[(j * side + i) as usize];
                            if g.is_none_or(|g| h > g.h) {
                                *g = Some(Cell { h, who: t.who });
                                any = true;
                            }
                        }
                    }
                }
            });
            if !any {
                continue;
            }
            // Runs along four directions.
            let cell = |i: i32, j: i32| -> Option<Option<Cell>> {
                (0..side)
                    .contains(&i)
                    .then_some(())
                    .filter(|_| (0..side).contains(&j))
                    .map(|_| grid[(j * side + i) as usize])
            };
            let dirs: [((i32, i32), f32); 4] = [
                ((1, 0), STEP_M),
                ((0, 1), STEP_M),
                ((1, 1), STEP_M * std::f32::consts::SQRT_2),
                ((1, -1), STEP_M * std::f32::consts::SQRT_2),
            ];
            for ((dx, dz), step) in dirs {
                // The start of every line in this direction.
                let starts: Vec<(i32, i32)> = match (dx, dz) {
                    (1, 0) => (0..side).map(|j| (0, j)).collect(),
                    (0, 1) => (0..side).map(|i| (i, 0)).collect(),
                    (1, 1) => (0..side)
                        .map(|j| (0, j))
                        .chain((1..side).map(|i| (i, 0)))
                        .collect(),
                    _ => (0..side)
                        .map(|j| (0, j))
                        .chain((1..side).map(|i| (i, side - 1)))
                        .collect(),
                };
                for (mut i, mut j) in starts {
                    let mut last: Option<Cell> = None;
                    let mut run: Vec<(i32, i32)> = Vec::new();
                    while let Some(v) = cell(i, j) {
                        match v {
                            Some(r) => {
                                let width = run.len() as f32 * step;
                                if let Some(l) = last
                                    && !run.is_empty()
                                    && width < SLIVER_M
                                    && (l.h - r.h).abs() <= ON_DY_M
                                {
                                    for &(ri, rj) in &run {
                                        // Only the block's core, in the tile.
                                        if !(margin..margin + core).contains(&ri)
                                            || !(margin..margin + core).contains(&rj)
                                        {
                                            continue;
                                        }
                                        let p = at(ri, rj);
                                        if !(c.keep)(Vec3::new(p.x, 0.0, p.y)) {
                                            continue;
                                        }
                                        let e = found.entry((g0.0 + ri, g0.1 + rj)).or_insert(
                                            SliverCell {
                                                width,
                                                a: l.who,
                                                b: r.who,
                                                h: 0.5 * (l.h + r.h),
                                            },
                                        );
                                        if width < e.width {
                                            *e = SliverCell {
                                                width,
                                                a: l.who,
                                                b: r.who,
                                                h: 0.5 * (l.h + r.h),
                                            };
                                        }
                                    }
                                }
                                last = Some(r);
                                run.clear();
                            }
                            None => {
                                if last.is_some() {
                                    run.push((i, j));
                                }
                                // A run already too wide: drop it.
                                if run.len() as f32 * step >= SLIVER_M {
                                    last = None;
                                    run.clear();
                                }
                            }
                        }
                        i += dx;
                        j += dz;
                    }
                }
            }
        }
    }
    places(c, &found, out);
}

/// Connected sliver cells as places (`road.sliver`, m²).
fn places(c: &Ctx<'_>, found: &HashMap<(i32, i32), SliverCell>, out: &mut Vec<RuleFinding>) {
    let mut keys: Vec<(i32, i32)> = found.keys().copied().collect();
    keys.sort_unstable();
    let mut seen: HashMap<(i32, i32), ()> = HashMap::new();
    let mut places: Vec<(Hit, usize, f32)> = Vec::new();
    for &k in &keys {
        if seen.contains_key(&k) {
            continue;
        }
        seen.insert(k, ());
        let mut stack = vec![k];
        let (mut n, mut narrow, mut first) = (0usize, f32::INFINITY, k);
        while let Some(q) = stack.pop() {
            n += 1;
            let s = found[&q];
            if s.width < narrow {
                narrow = s.width;
                first = q;
            }
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let r = (q.0 + dx, q.1 + dz);
                    if found.contains_key(&r) && !seen.contains_key(&r) {
                        seen.insert(r, ());
                        stack.push(r);
                    }
                }
            }
        }
        let s = found[&first];
        let at = Vec3::new(
            first.0 as f32 * STEP_M + 0.5 * STEP_M,
            s.h,
            first.1 as f32 * STEP_M + 0.5 * STEP_M,
        );
        places.push((
            Hit {
                at,
                who: s.a,
                other: Some(s.b),
            },
            n,
            narrow,
        ));
    }
    places.sort_by_key(|p| std::cmp::Reverse(p.1));
    for (h, n, narrow) in places {
        let area = n as f32 * STEP_M * STEP_M;
        if area > AREA_MIN_M2 {
            out.push(c.finding(
                "road.sliver",
                h,
                n,
                area,
                format!(
                    "{area:.1} m² of ground {narrow:.2} m wide at its narrowest between {:?} and {:?}",
                    h.who,
                    h.other.unwrap_or(Who::Joint)
                ),
            ));
        }
    }
}
