//! Apply the bed and its surface in the same mesh build. A zone cut
//! through the detail leaves the original tile intact. The original grid
//! vertices remain at the start of the terrain for height queries.

use bevy::math::{Vec2, Vec3};
use ocw_world::landuse::{LandClass, LandUseTile};
use ocw_world::package::{TileKey, WorldPackage};
use ocw_world::water_detail::{Surface, WaterTile};
use std::sync::Arc;

use super::{
    Join, KIND_DRAPED, KIND_LAKE, KIND_POND, KIND_RIVER, KIND_STREAM, Keep, MeshArrays,
    stream_depth,
};

/// Keep the same bed and current for a native visual comparison.
pub(crate) fn banks_enabled() -> bool {
    static ENABLED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        !matches!(std::env::var("OCW_WATER_BANKS").as_deref(), Ok("0" | "off"))
    });
    *ENABLED
}

/// A narrow stream has its own surface. The much wider, filtered water
/// class underneath would show up as a broad stripe wherever a fitted
/// channel ends. Restore only the ground tint, leaving the original land
/// use, levels and geometry available to all the other tile users.
pub(crate) fn bank_colours(
    pkg: &WorldPackage,
    key: TileKey,
    patch: Option<&WaterTile>,
    lu: &LandUseTile,
    cells: u32,
) -> Option<LandUseTile> {
    let n = pkg.samples.checked_sub(1)?;
    let lines = pkg
        .look
        .water_lines
        .as_ref()
        .and_then(|w| w.tiles.get(&key));
    if !banks_enabled()
        || n == 0
        || cells < n
        || !cells.is_multiple_of(n)
        || (patch.is_none() && lines.is_none())
    {
        return None;
    }
    let scale = cells / n;
    let mut dry: Option<LandUseTile> = None;
    let mut restore = |c: u32, r: u32, replace_area: bool| {
        let k = (r * cells + c) as usize;
        if lu.classes[k] != LandClass::Water
            || dry
                .as_ref()
                .is_some_and(|map| map.classes[k] != LandClass::Water)
        {
            return;
        }
        // Keep any lake, sea or wide river which supplies its own surface.
        if !replace_area && !lu.water.is_empty() {
            let i = (n + 1) * (r / scale) + c / scale;
            if [i, i + 1, i + n + 1, i + n + 2]
                .iter()
                .all(|&j| lu.water_level(j).is_some())
            {
                return;
            }
        }
        let mut best = (u32::MAX, LandClass::Meadow);
        for j in r.saturating_sub(2)..=(r + 2).min(cells - 1) {
            for i in c.saturating_sub(2)..=(c + 2).min(cells - 1) {
                let ground = lu.classes[(j * cells + i) as usize];
                let d = i.abs_diff(c).pow(2) + j.abs_diff(r).pow(2);
                if d < best.0 && ground != LandClass::Water {
                    best = (d, ground);
                }
            }
        }
        // The ground colour pass still needs the levels of every
        // other pond or river on this tile.
        dry.get_or_insert_with(|| lu.clone()).classes[k] = best.1;
    };
    if let Some(patch) = patch {
        for (&id, cell) in &patch.cells {
            let (x, z) = (id % n, id / n);
            for r in z * scale..(z + 1) * scale {
                for c in x * scale..(x + 1) * scale {
                    restore(c, r, cell.replace_area);
                }
            }
        }
    }
    if let Some(lines) = lines
        && let Some(width_m) = lines
            .iter()
            .map(|l| l.width_m)
            .filter(|&w| w < 8.)
            .reduce(f32::max)
    {
        // A narrow line can also run through a much wider mapped
        // river (the Gran Valira). Keep the riverbed wherever water
        // extends beyond the cells the lines alone could have marked.
        // Mark every bend first so it never looks like a wider bed.
        let mut ribbon = vec![false; lu.classes.len()];
        let mut marked = Vec::new();
        stream_cells(pkg, key, lines, cells, |c, r| {
            let i = (r * cells + c) as usize;
            if lu.classes[i] == LandClass::Water && !ribbon[i] {
                ribbon[i] = true;
                marked.push((c, r));
            }
        });
        // A diagonal can have the line's own cells on all four sides.
        // On an asymmetric bed only one side of the line touches the
        // wider water. Find these contacts before protecting the rest of
        // the cross-section, so the protection never spreads downstream.
        let beyond = |c: u32, r: u32| {
            let i = (r * cells + c) as usize;
            lu.classes[i] == LandClass::Water && !ribbon[i]
        };
        let mut contacts = Vec::new();
        for &(c, r) in &marked {
            if (c > 0 && beyond(c - 1, r))
                || (c + 1 < cells && beyond(c + 1, r))
                || (r > 0 && beyond(c, r - 1))
                || (r + 1 < cells && beyond(c, r + 1))
            {
                contacts.push((c, r));
            }
        }
        // Even a very thin line can cover two cells (see stream_cells).
        let width = (width_m * cells as f32 / pkg.tile_size_m).ceil().max(2.) as u32;
        let d = (width - 1).min(cells - 1);
        for (c, r) in contacts {
            let left = c.saturating_sub(d);
            let right = (c + d).min(cells - 1);
            for z in r.saturating_sub(d)..=(r + d).min(cells - 1) {
                ribbon[(z * cells + left) as usize..=(z * cells + right) as usize].fill(false);
            }
        }
        for (c, r) in marked {
            if ribbon[(r * cells + c) as usize] {
                restore(c, r, false);
            }
        }
    }
    dry
}

fn stream_cells(
    pkg: &WorldPackage,
    key: TileKey,
    lines: &[ocw_world::water_lines::WaterLine],
    cells: u32,
    mut visit: impl FnMut(u32, u32),
) {
    // Mirror landuse::rasterise_pieces: it marks at least half the
    // diagonal on either side. Visit only cells close to each span.
    let step = pkg.tile_size_m / cells as f32;
    let origin = Vec2::from(key.origin(f64::from(pkg.tile_size_m)).map(|x| x as f32));
    let local = |p: [f32; 4]| (Vec2::new(p[0], p[2]) - origin) / step;
    for l in lines.iter().filter(|l| l.width_m < 8.) {
        let radius = (l.half_width() / step).max(0.71);
        for w in l.points.windows(2) {
            let (a, b) = (local(w[0]), local(w[1]));
            let ab = b - a;
            let len2 = ab.length_squared();
            if len2 <= 0. || !len2.is_finite() {
                continue;
            }
            let range = |a: f32, b: f32| {
                let lo = (a.min(b) - radius) as u32;
                let hi = ((a.max(b) + radius).ceil() as u32).min(cells);
                lo..hi
            };
            for r in range(a.y, b.y) {
                for c in range(a.x, b.x) {
                    let p = Vec2::new(c as f32 + 0.5, r as f32 + 0.5);
                    let t = ((p - a).dot(ab) / len2).clamp(0., 1.);
                    if p.distance_squared(a + t * ab) <= radius * radius {
                        visit(c, r);
                    }
                }
            }
        }
    }
}

pub(crate) fn active(
    pkg: &WorldPackage,
    key: TileKey,
    keep: Keep,
    terrain: &MeshArrays,
) -> Option<Arc<WaterTile>> {
    let patch = WaterTile::of(pkg, key)?;
    let o = key.origin(f64::from(pkg.tile_size_m));
    let n = pkg.samples - 1;
    let s = pkg.spacing_m();
    if let Some(draw) = keep
        && patch.cells.keys().any(|&cell| {
            !draw([
                o[0] + (f64::from(cell % n) + 0.5) * s,
                o[1] + (f64::from(cell / n) + 0.5) * s,
            ])
        })
    {
        return None;
    }
    // Client-side place and junction cuts can lower the grid after a
    // world was built. Never open a crack against one of those corners.
    for v in &patch.vertices {
        if v.shore_m <= -(s as f32) {
            let [x, h, z] = v.bed;
            let grid = |c: f32| (c / s as f32).round() as usize;
            if terrain
                .positions
                .get(grid(z) * pkg.samples as usize + grid(x))?[1]
                != h
            {
                return None;
            }
        }
    }
    pkg.look.water_detail.get(&key).cloned()
}

// The same piecewise-linear interpolation as TileGround. At the far
// transition the new bed must reach the same coarse grid as its margin.
fn coarse(terrain: &MeshArrays, n: usize, x: f32, z: f32) -> f32 {
    let (i, k) = ((x as usize).min(n - 2), (z as usize).min(n - 2));
    let (u, v) = (x - i as f32, z - k as f32);
    let at = |i, k| {
        let j: usize = k * n + i;
        terrain.positions[j][1] + terrain.uvs_b[j][0]
    };
    let (b, c) = (at(i + 1, k), at(i, k + 1));
    if u + v <= 1. {
        let a = at(i, k);
        a + u * (b - a) + v * (c - a)
    } else {
        let d = at(i + 1, k + 1);
        d + (1. - u) * (c - d) + (1. - v) * (b - d)
    }
}

/// Ease from the original ribbon into a fitted bed over the same ten metres as the bed.
/// Follow the bed's own distance along the channel. Projecting on the
/// last straight section cuts the outer bank off at a bend. Walk only
/// connected faces so a nearby stream with the same stations is untouched.
pub(super) fn transitions<'a>(
    patch: &WaterTile,
    joins: &'a [Join],
    origin: Vec2,
    cells: u32,
) -> Vec<Option<(&'a Join, f32)>> {
    if joins.is_empty() || !banks_enabled() {
        return Vec::new();
    }
    const LENGTH: f32 = ocw_world::water_detail::TAPER_M;
    const EPS: f32 = 0.01;
    let step = patch.size_m / cells as f32;
    // A vertex on a grid edge belongs to both cells. WDET rounds
    // positions to 1/1024 m and the ride origin may be kilometres away.
    let near = |x: f32| ((x - EPS) / step) as u32..=(((x + EPS) / step) as u32).min(cells - 1);
    let faces = |p: Vec2| {
        near(p.y)
            .flat_map(move |z| near(p.x).filter_map(move |x| patch.cells.get(&(z * cells + x))))
            .flat_map(|cell| &cell.faces)
            .filter(|f| f.surface != Surface::Pond)
    };
    let point = |i: u32| {
        let [x, _, z] = patch.vertices[i as usize].bed;
        Vec2::new(x, z)
    };
    let mut weights = vec![None; patch.vertices.len()];
    let mut pending = Vec::new();
    for j in joins {
        if j.half < EPS {
            continue;
        }
        let centre = j.centre - origin;
        let distance = |i| point(i).distance_squared(centre);
        let Some(start) = faces(centre)
            .filter(|f| f.surface == Surface::Stream)
            .flat_map(|f| f.indices)
            .filter(|&i| distance(i) < EPS * EPS)
            .min_by(|&a, &b| distance(a).total_cmp(&distance(b)))
        else {
            continue;
        };
        let station = patch.vertices[start as usize].station_m;
        pending.push(start);
        while let Some(i) = pending.pop() {
            let v = patch.vertices[i as usize];
            let along = (v.station_m - station).abs();
            // The dry lip takes part. Below -1 m the ground is unchanged.
            if v.shore_m <= -1. || along >= LENGTH {
                continue;
            }
            let u = along / LENGTH;
            let t = 1. - u * u * (3. - 2. * u);
            let entry = &mut weights[i as usize];
            if entry.is_some_and(|(_, w)| w >= t) {
                continue;
            }
            *entry = Some((j, t));
            for f in faces(point(i)) {
                if f.indices.contains(&i) {
                    pending.extend(f.indices);
                }
            }
        }
    }
    weights
}

pub(crate) fn apply(
    patch: &WaterTile,
    n: usize,
    terrain: &mut MeshArrays,
    water: &mut MeshArrays,
    joins: &[Join],
) {
    // All original indices still name grid corners, in sixes per cell.
    // Both streams of cells are in row order. Walk them once.
    let mut cells = patch.cells.keys().copied().peekable();
    let mut dst = 0;
    for start in (0..terrain.indices.len()).step_by(6) {
        let a = terrain.indices[start] as usize;
        let cell = (a - a / n) as u32;
        if cells.next_if_eq(&cell).is_some() {
            continue;
        }
        if dst != start {
            terrain.indices.copy_within(start..start + 6, dst);
        }
        dst += 6;
    }
    debug_assert!(cells.next().is_none());
    terrain.indices.truncate(dst);
    let base = terrain.positions.len() as u32;
    let [ox, _, oz] = terrain.positions[0];
    let ends = transitions(patch, joins, Vec2::new(ox, oz), (n - 1) as u32);
    // Standalone beds without a continuing line have no target current
    // or cross section. Use their stored end rows, once, in that case.
    let isolated = (joins.is_empty() && !patch.replaced.is_empty()).then(|| {
        let stops = patch.ends();
        patch
            .vertices
            .iter()
            .map(|v| stops.shows(v.bed[0], v.bed[2]))
            .collect::<Vec<_>>()
    });
    let step = patch.size_m / (n - 1) as f32;
    let mut normals = vec![Vec3::ZERO; patch.vertices.len()];
    let mut wet = vec![u32::MAX; patch.vertices.len()];
    let banks = banks_enabled();
    let flow = !water.uvs_b.is_empty() || (!patch.replaced.is_empty() && super::currents_enabled());
    if flow {
        water.uvs_b.resize(water.positions.len(), [0.; 2]);
    }
    for (j, v) in patch.vertices.iter().enumerate() {
        let [x, h, z] = v.bed;
        let far = coarse(terrain, n, x / step, z / step);
        terrain.positions.push([ox + x, h, oz + z]);
        terrain.colors.push([1.; 4]);
        terrain.uvs.push([x / patch.size_m, z / patch.size_m]);
        // The signed distance interpolates across the shore at 1.
        // Original ground has 0 in this slot. The dry corners are
        // negative so the effect ends before the unchanged grid.
        let mut shore = if banks {
            1. + v.shore_m.clamp(-step, 2.)
        } else {
            0.
        };
        if shore > 0. {
            if let Some(&Some((_, t))) = ends.get(j) {
                shore *= 1. - t;
            } else if let Some(show) = &isolated {
                shore *= show[j];
            }
        }
        terrain.uvs_b.push([far - h, shore]);
    }
    for f in patch.cells.values().flat_map(|c| &c.faces) {
        let [a, b, c] = f
            .indices
            .map(|i| Vec3::from(patch.vertices[i as usize].bed));
        let normal = (b - a).cross(c - a);
        let kind = match f.surface {
            Surface::Bank => None,
            Surface::Pond => Some(if banks { KIND_POND } else { KIND_LAKE }),
            Surface::Stream => Some(if banks { KIND_STREAM } else { KIND_RIVER }),
        };
        for i in f.indices {
            terrain.indices.push(base + i);
            let j = i as usize;
            normals[j] += normal;
            let Some(mut kind) = kind else {
                continue;
            };
            if wet[j] == u32::MAX {
                let v = patch.vertices[j];
                let [x, h, z] = v.bed;
                wet[j] = water.positions.len() as u32;
                water.positions.push([ox + x, v.level, oz + z]);
                water.normals.push([0., 1., 0.]);
                water.colors.push([1.; 4]);
                // At a draped join the bed is slightly below the wet
                // edge. Fade it like the adjoining zero-depth bank.
                let mut depth = if f.surface == Surface::Stream {
                    (v.level - h).min(stream_depth(v.shore_m))
                } else {
                    v.level - h
                };
                // Match the ribbon at every point across the section,
                // including a stream wider than two metres. The bank
                // tapers into the wet gravel drawn on the ribbon.
                let mut velocity = Vec2::from(v.flow);
                if f.surface == Surface::Stream
                    && let Some(&Some((end, t))) = ends.get(j)
                {
                    let across = (v.shore_m / end.half).clamp(0., 1.);
                    let target = stream_depth(across);
                    depth += t * (target - depth);
                    kind += t * (KIND_DRAPED - kind);
                    velocity = velocity.lerp(end.velocity * (0.35 + 0.65 * across), t);
                } else if f.surface == Surface::Stream
                    && let Some(show) = &isolated
                {
                    kind = KIND_RIVER + (kind - KIND_RIVER) * show[j];
                    velocity *= show[j];
                }
                water.uvs.push([depth, kind]);
                if flow {
                    water.uvs_b.push(if f.surface == Surface::Stream {
                        velocity.to_array()
                    } else {
                        [0.; 2]
                    });
                }
            }
            water.indices.push(wet[j]);
        }
    }
    // Untouched corners keep the original normals. Computing them
    // from just one side of the seam makes the cut visible in sunlight.
    for (v, normal) in patch.vertices.iter().zip(normals) {
        let [x, _, z] = v.bed;
        let normal = if v.shore_m <= -step {
            let (i, k) = ((x / step).round() as usize, (z / step).round() as usize);
            terrain.normals[k.min(n - 1) * n + i.min(n - 1)]
        } else {
            normal.normalize_or(Vec3::Y).to_array()
        };
        terrain.normals.push(normal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::water_detail::{Cell, Face, TAPER_M, Vertex};

    /// The end of a detailed stream was a straight cut with a rim of stones
    /// beside a plain ribbon half as wide in another colour (Malbun,
    /// 2026-12-29): bank, colour and current fade out towards it.
    #[test]
    fn a_stream_with_a_bed_fades_into_the_plain_ribbon_at_its_end() {
        // One row of 5 m cells, all water, from the plain ribbon at x = 5.
        const N: usize = 12;
        let vertex = |x: f32, z: f32| Vertex {
            bed: [x, 9.6, z],
            level: 10.0,
            flow: if x == 5.0 { [0.0; 2] } else { [0.8, 0.0] },
            station_m: x,
            shore_m: if x == 5.0 { 0.0 } else { 0.5 },
        };
        let mut patch = WaterTile {
            size_m: 55.0,
            ..Default::default()
        };
        for i in 1..=9u32 {
            let a = patch.vertices.len() as u32;
            for (x, z) in [(i, 1), (i + 1, 1), (i, 2), (i + 1, 2)] {
                patch.vertices.push(vertex(x as f32 * 5.0, z as f32 * 5.0));
            }
            patch.cells.insert(
                (N as u32 - 1) + i,
                Cell {
                    replace_area: false,
                    faces: [[a, a + 2, a + 1], [a + 1, a + 2, a + 3]]
                        .map(|indices| Face {
                            indices,
                            surface: Surface::Stream,
                        })
                        .to_vec(),
                },
            );
        }
        patch.replaced.insert([0, 0]);
        patch.check(N as u32).unwrap();
        let mut terrain = MeshArrays::default();
        for k in 0..N {
            for i in 0..N {
                terrain
                    .positions
                    .push([i as f32 * 5.0, 10.0, k as f32 * 5.0]);
                terrain.normals.push([0.0, 1.0, 0.0]);
                terrain.uvs_b.push([0.0; 2]);
            }
        }
        for k in 0..N as u32 - 1 {
            for i in 0..N as u32 - 1 {
                let a = k * N as u32 + i;
                let b = a + N as u32;
                terrain.indices.extend([a, b, a + 1, a + 1, b, b + 1]);
            }
        }
        let mut water = MeshArrays::default();
        apply(&patch, N, &mut terrain, &mut water, &[]);
        let currents = super::super::currents_enabled();
        assert_eq!(water.uvs_b.is_empty(), !currents);
        let mut rows: Vec<_> = (water.positions.iter())
            .zip(&water.uvs)
            .zip(water.uvs_b.iter().chain(std::iter::repeat(&[0.; 2])))
            .map(|((p, uv), flow)| (p[0], uv[1], flow[0]))
            .collect();
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        // It begins as the plain ribbon is drawn, and grows to the whole.
        assert_eq!((rows[0].1, rows[0].2), (KIND_RIVER, 0.0));
        for w in rows.windows(2) {
            assert!(w[1].1 >= w[0].1 && w[1].2 >= w[0].2, "{w:?}");
        }
        for r in rows.iter().filter(|r| r.0 >= 5.0 + TAPER_M) {
            assert_eq!(r.2, if currents { 0.8 } else { 0. });
            assert_eq!(
                r.1,
                if banks_enabled() {
                    KIND_STREAM
                } else {
                    KIND_RIVER
                }
            );
        }
        // No damp bank on the ground at the end, the whole one inside.
        let bank = |x: f32| {
            (terrain.positions.iter().zip(&terrain.uvs_b).skip(N * N))
                .filter(|(p, _)| p[0] == x)
                .map(|(_, uv)| uv[1])
                .fold(0.0, f32::max)
        };
        assert_eq!(bank(5.0), 0.0);
        if banks_enabled() {
            assert!(bank(10.0) > 0.3 && bank(10.0) < 1.2, "{}", bank(10.0));
            assert_eq!(bank(25.0), 1.5);
        }
    }
}
