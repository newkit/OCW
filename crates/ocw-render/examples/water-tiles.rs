//! Check the stream faces and road clearance on local Earth tiles.
//! See docs/testing/water.md for the inputs and limits of this check.

use std::io::{self, BufRead};
use std::time::Instant;

use bevy::math::{Vec2, Vec3};
use ocw_render::bridges::bridges_near;
use ocw_render::junction_mesh::PackageJunctions;
use ocw_render::package::{MeshArrays, build_tile_meshes, tile_road_meshes, water_arrays};
use ocw_render::road_holes::SurfaceIndex;
use ocw_render::road_mesh::{Kind, decode_b};
use ocw_render::water::{draped_arrays, ribbon_arrays, under_roads};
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

/// The road across its whole width: `lanes` the carriageways, squares and
/// junction surfaces with the sidewalks, else the shoulders and kerbs.
fn pavement(roads: &MeshArrays, lanes: bool) -> SurfaceIndex {
    let mut m = MeshArrays::default();
    for t in roads.indices.as_chunks::<3>().0 {
        let kind = decode_b(roads.uvs_b[t[0] as usize][0]).1;
        let lane = kind == Kind::Surface as u8 || kind == Kind::Sidewalk as u8;
        let edge = kind == Kind::Shoulder as u8 || kind == Kind::Kerb as u8;
        let p = t.map(|i| roads.positions[i as usize]);
        let [a, b, c] = p.map(Vec3::from);
        let flat = (b - a).cross(c - a).y.abs() > 1e-8;
        if flat && (if lanes { lane } else { edge }) {
            m.positions.extend(p);
        }
    }
    m.indices = (0..m.positions.len() as u32).collect();
    let mut index = SurfaceIndex::new();
    index.add(&m);
    index
}

/// Probes where the ground lies over the stream.
fn buried(mesh: &MeshArrays, ground: &dyn Fn(f64, f64) -> Option<f64>) -> [usize; 2] {
    let mut n = [0; 2];
    for [a, b, c] in faces(mesh) {
        for p in [(a + b) / 2., (a + c) / 2., (b + c) / 2., (a + b + c) / 3.] {
            if let Some(g) = ground(f64::from(p.x), f64::from(p.z)) {
                n[0] += usize::from(g > f64::from(p.y));
                n[1] += 1;
            }
        }
    }
    n
}

fn invalid_face(&[a, b, c]: &[Vec3; 3]) -> bool {
    let up = (b - a).cross(c - a).y;
    !up.is_finite() || up <= 0.
}

fn main() -> Result<(), String> {
    let (mut tiles, mut streams, mut areas, mut invalid) = (0, 0, 0, 0);
    // On the lanes, on the shoulders.
    let (mut before, mut after, mut detailed) = ([0; 2], [0; 2], 0);
    let (mut old_buried, mut new_buried) = ([0; 2], [0; 2]);
    let (mut pieces, mut drape_times) = (0, Vec::new());
    let mut times = Vec::new();
    for path in io::stdin().lock().lines() {
        let path = path.map_err(|e| e.to_string())?;
        let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
        let (head, pkg) = read_tile(&bytes)?;
        let (&key, tile) = pkg.tiles.first_key_value().ok_or("missing tile")?;
        let ground = |x: f64, z: f64| pkg.surface_height(x, z);
        let raw = ribbon_arrays(&pkg, key, None, &ground);
        let start = Instant::now();
        let mut mesh = draped_arrays(&pkg, key, None, &ground, None);
        let drape_time = start.elapsed();
        let area = pkg
            .landuse
            .as_ref()
            .and_then(|l| l.tiles.get(&key))
            .map(|lu| water_arrays(&pkg, tile, lu))
            .unwrap_or_default();
        tiles += 1;
        streams += raw.indices.len() / 3;
        pieces += mesh.indices.len() / 3;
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
        let index = [pavement(&roads, true), pavement(&roads, false)];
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
            let close: usize = index.iter().map(|i| close_to_road(&drawn.water, i)).sum();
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
        drape_times.push(drape_time);
        for (sum, mesh) in [(&mut old_buried, &raw), (&mut new_buried, &mesh)] {
            let n = buried(mesh, &ground);
            sum[0] += n[0];
            sum[1] += n[1];
        }
        for (sum, i) in before.iter_mut().zip(&index) {
            *sum += close_to_road(&mesh, i);
        }
        let start = Instant::now();
        under_roads(&mut mesh, &roads);
        times.push(start.elapsed());
        let remaining = [0, 1].map(|i| close_to_road(&mesh, &index[i]));
        if remaining != [0; 2] {
            eprintln!("{} has close samples {remaining:?}", head.tile.name());
            after[0] += remaining[0];
            after[1] += remaining[1];
        }
    }
    if tiles == 0 {
        return Err("Supply one tile path per line on stdin".into());
    }
    println!(
        "{tiles} tiles, {streams} stream faces cut into {pieces}, {areas} area faces, {invalid} invalid"
    );
    println!(
        "Stream samples within 49 mm of the road or above it, on [lanes, shoulders]: \
         {before:?} before, {after:?} after"
    );
    println!(
        "Samples with the ground over the water, of all: {old_buried:?} with straight faces, \
         {new_buried:?} on the ground"
    );
    drape_times.sort_unstable();
    if let Some(p95) = drape_times.get(drape_times.len() * 95 / 100) {
        println!(
            "Laid on the ground in median {:?}, p95 {p95:?} per tile",
            drape_times[drape_times.len() / 2]
        );
    }
    times.sort_unstable();
    if !times.is_empty() {
        println!(
            "{} tiles with streams, median {:?}, p95 {:?} for the crossing check",
            times.len(),
            times[times.len() / 2],
            times[times.len() * 95 / 100]
        );
    }
    if invalid > 0 || after != [0; 2] || detailed > 0 {
        return Err("Check the listed tiles".into());
    }
    Ok(())
}
