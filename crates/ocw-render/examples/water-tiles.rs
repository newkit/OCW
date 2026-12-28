//! Check the stream faces and road clearance on local Earth tiles.
//! See docs/testing/water.md for the inputs and limits of this check.

use std::io::{self, BufRead};
use std::time::Instant;

use bevy::math::{Vec2, Vec3};
use ocw_render::bridges::bridges_near;
use ocw_render::junction_mesh::PackageJunctions;
use ocw_render::package::{MeshArrays, build_tile_meshes, tile_road_meshes, water_arrays};
use ocw_render::road_holes::SurfaceIndex;
use ocw_render::road_seams::surface_triangles;
use ocw_render::water::{ribbon_arrays, under_roads};
use ocw_world::grid::files::read_tile;

fn faces(mesh: &MeshArrays) -> impl Iterator<Item = [Vec3; 3]> {
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| t.map(|i| Vec3::from(mesh.positions[i as usize])))
}

/// Count individual probes. Shared edges and corners count for each face.
fn close_to_road(mesh: &MeshArrays, index: &SurfaceIndex) -> usize {
    faces(mesh)
        .flat_map(|[a, b, c]| {
            [
                a,
                b,
                c,
                (a + b) / 2.,
                (a + c) / 2.,
                (b + c) / 2.,
                (a + b + c) / 3.,
            ]
        })
        .filter_map(|p| index.probe_near(Vec2::new(p.x, p.z), p.y, 0.).1)
        .filter(|&gap| gap > -4.5 && gap < 0.049)
        .count()
}

fn invalid_face(&[a, b, c]: &[Vec3; 3]) -> bool {
    let up = (b - a).cross(c - a).y;
    !up.is_finite() || up <= 0.
}

fn main() -> Result<(), String> {
    let (mut tiles, mut streams, mut areas, mut invalid) = (0, 0, 0, 0);
    let (mut before, mut after, mut detailed) = (0, 0, 0);
    let mut times = Vec::new();
    for path in io::stdin().lock().lines() {
        let path = path.map_err(|e| e.to_string())?;
        let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
        let (head, pkg) = read_tile(&bytes)?;
        let (&key, tile) = pkg.tiles.first_key_value().ok_or("missing tile")?;
        let mut mesh = ribbon_arrays(&pkg, key, None, &|x, z| pkg.surface_height(x, z));
        let area = pkg
            .landuse
            .as_ref()
            .and_then(|l| l.tiles.get(&key))
            .map(|lu| water_arrays(&pkg, tile, lu))
            .unwrap_or_default();
        tiles += 1;
        streams += mesh.indices.len() / 3;
        areas += area.indices.len() / 3;
        let bad = faces(&mesh)
            .chain(faces(&area))
            .filter(invalid_face)
            .count();
        if bad > 0 {
            eprintln!("{} has {bad} invalid faces", head.tile.name());
            invalid += bad;
        }
        let detail = pkg.look.water_detail.get(&key);
        if mesh.indices.is_empty() && detail.is_none() {
            continue;
        }
        let near = bridges_near(&pkg, key);
        let junctions = PackageJunctions::new(&pkg);
        let roads = tile_road_meshes(&pkg, tile, &near, None, junctions.as_ref()).roads;
        let mut pavement = MeshArrays::default();
        pavement.positions = surface_triangles(&roads).into_iter().flatten().collect();
        pavement.indices = (0..pavement.positions.len() as u32).collect();
        let mut index = SurfaceIndex::new();
        index.add(&pavement);
        if let Some(detail) = detail {
            // Validate the actual combined mesh as well as both fallback
            // surfaces. In particular WDET can occur without a ribbon.
            let drawn = build_tile_meshes(&pkg, key).ok_or("tile build failed")?;
            if drawn.terrain.positions.len() != tile.heights.len() + detail.vertices.len() {
                return Err(format!(
                    "{} fell back to the original ground",
                    head.tile.name()
                ));
            }
            let bad = faces(&drawn.water).filter(invalid_face).count();
            let close = close_to_road(&drawn.water, &index);
            println!(
                "{} detail with {} cells, {} water triangles, {bad} invalid, {close} close samples",
                head.tile.name(),
                detail.cells.len(),
                drawn.water.indices.len() / 3
            );
            invalid += bad;
            detailed += close;
        }
        if mesh.indices.is_empty() {
            continue;
        }
        before += close_to_road(&mesh, &index);
        let start = Instant::now();
        under_roads(&mut mesh, &roads);
        times.push(start.elapsed());
        let remaining = close_to_road(&mesh, &index);
        if remaining > 0 {
            eprintln!("{} has {remaining} close samples", head.tile.name());
            after += remaining;
        }
    }
    if tiles == 0 {
        return Err("Supply one tile path per line on stdin".into());
    }
    println!("{tiles} tiles, {streams} stream and {areas} area faces, {invalid} invalid");
    println!("Stream samples within 49 mm of the road or above it: {before} before, {after} after");
    times.sort_unstable();
    if !times.is_empty() {
        println!(
            "{} tiles with streams, median {:?}, p95 {:?} for the crossing check",
            times.len(),
            times[times.len() / 2],
            times[times.len() * 95 / 100]
        );
    }
    if invalid > 0 || after > 0 || detailed > 0 {
        return Err("Check the listed tiles".into());
    }
    Ok(())
}
