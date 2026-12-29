//! Apply the bed and its surface in the same mesh build. A zone cut
//! through the detail leaves the original tile intact. The original grid
//! vertices remain at the start of the terrain for height queries.

use bevy::math::Vec3;
use ocw_world::landuse::{LandClass, LandUseTile};
use ocw_world::package::{TileKey, WorldPackage};
use ocw_world::water_detail::{Surface, WaterTile};
use std::sync::Arc;

use super::{KIND_LAKE, KIND_POND, KIND_RIVER, KIND_STREAM, Keep, MeshArrays};

/// Keep the same bed and current for a native visual comparison.
pub(crate) fn banks_enabled() -> bool {
    static ENABLED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        !matches!(std::env::var("OCW_WATER_BANKS").as_deref(), Ok("0" | "off"))
    });
    *ENABLED
}

/// OCW's colour map paints water over entire land-use cells. A narrow
/// fitted stream would leave a blue halo on the grass. Continue the
/// nearest dry ground under it before filtering and making mip levels.
/// Only the tint changes. The original areas, plants and classes stay
/// in the tile for the fallback and for other users of the land use.
pub(crate) fn bank_colours(
    patch: &WaterTile,
    n: u32,
    lu: &LandUseTile,
    cells: u32,
) -> Option<LandUseTile> {
    if !banks_enabled() || cells < n || !cells.is_multiple_of(n) {
        return None;
    }
    let scale = cells / n;
    let mut dry = None;
    for (&id, cell) in &patch.cells {
        let (x, z) = (id % n, id / n);
        if !cell.replace_area && !lu.water.is_empty() {
            let i = (n + 1) * z + x;
            if [i, i + 1, i + n + 1, i + n + 2]
                .iter()
                .all(|&j| lu.water_level(j).is_some())
            {
                continue;
            }
        }
        for r in z * scale..(z + 1) * scale {
            for c in x * scale..(x + 1) * scale {
                let k = (r * cells + c) as usize;
                if lu.classes[k] != LandClass::Water {
                    continue;
                }
                let map = dry.get_or_insert_with(|| LandUseTile {
                    classes: lu.classes.clone(),
                    water: Vec::new(),
                });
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
                map.classes[k] = best.1;
            }
        }
    }
    dry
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

pub(crate) fn apply(patch: &WaterTile, n: usize, terrain: &mut MeshArrays, water: &mut MeshArrays) {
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
    let step = patch.size_m / (n - 1) as f32;
    let mut normals = vec![Vec3::ZERO; patch.vertices.len()];
    let mut wet = vec![u32::MAX; patch.vertices.len()];
    let banks = banks_enabled();
    let flow = !patch.replaced.is_empty() && super::currents_enabled();
    if flow {
        water.uvs_b.resize(water.positions.len(), [0.; 2]);
    }
    // Towards the plain ribbon at a stream's end the damp bank, the water's
    // clear colour and its current fade out: no edge where the detail stops.
    let ends = patch.ends();
    let shows: Vec<f32> = patch
        .vertices
        .iter()
        .map(|v| ends.shows(v.bed[0], v.bed[2]))
        .collect();
    for (v, shows) in patch.vertices.iter().zip(&shows) {
        let [x, h, z] = v.bed;
        let far = coarse(terrain, n, x / step, z / step);
        terrain.positions.push([ox + x, h, oz + z]);
        terrain.colors.push([1.; 4]);
        terrain.uvs.push([x / patch.size_m, z / patch.size_m]);
        // The signed distance interpolates across the shore at 1.
        // Original ground has 0 in this slot. The dry corners are
        // negative so the effect ends before the unchanged grid.
        let shore = if banks {
            (1. + v.shore_m.clamp(-step, 2.)) * shows
        } else {
            0.
        };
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
            Surface::Stream => Some(KIND_RIVER),
        };
        for i in f.indices {
            terrain.indices.push(base + i);
            let j = i as usize;
            normals[j] += normal;
            let Some(kind) = kind else {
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
                let depth = if f.surface == Surface::Stream {
                    (v.level - h).min(0.37 * v.shore_m - 0.02)
                } else {
                    v.level - h
                };
                // Keep the draped end row exactly like the old ribbon.
                // Its zero velocity is in the tile even with motion off.
                let kind = if banks && f.surface == Surface::Stream {
                    KIND_RIVER + (KIND_STREAM - KIND_RIVER) * shows[j]
                } else {
                    kind
                };
                water.uvs.push([depth, kind]);
                if flow {
                    water.uvs_b.push(if f.surface == Surface::Stream {
                        v.flow.map(|c| c * shows[j])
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
        apply(&patch, N, &mut terrain, &mut water);
        let mut rows: Vec<_> = (water.positions.iter())
            .zip(&water.uvs)
            .zip(&water.uvs_b)
            .map(|((p, uv), flow)| (p[0], uv[1], flow[0]))
            .collect();
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        // It begins as the plain ribbon is drawn, and grows to the whole.
        assert_eq!((rows[0].1, rows[0].2), (KIND_RIVER, 0.0));
        for w in rows.windows(2) {
            assert!(w[1].1 >= w[0].1 && w[1].2 >= w[0].2, "{w:?}");
        }
        for r in rows.iter().filter(|r| r.0 >= 5.0 + TAPER_M) {
            assert_eq!(r.2, 0.8);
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
