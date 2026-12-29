//! Decode and mesh time per grid tile: tiles as `NAME PATH` lines on stdin.
use std::io::BufRead;
use std::time::Instant;

use ocw_render::package::build_tile_meshes;
use ocw_world::grid::files::read_tile;

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn main() -> Result<(), String> {
    for l in std::io::stdin().lock().lines() {
        let path = l.map_err(|e| e.to_string())?;
        let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
        let (mut dec, mut mesh, mut info) = (vec![], vec![], String::new());
        for _ in 0..7 {
            let t = Instant::now();
            let (_, pkg) = read_tile(&bytes)?;
            dec.push(t.elapsed().as_secs_f64() * 1e3);
            let key = *pkg.tiles.keys().next().ok_or("no tile")?;
            let t = Instant::now();
            let m = build_tile_meshes(&pkg, key).ok_or("no mesh")?;
            mesh.push(t.elapsed().as_secs_f64() * 1e3);
            info = format!(
                "terrain {} tri, water {} tri, detail {} cells",
                m.terrain.indices.len() / 3,
                m.water.indices.len() / 3,
                pkg.look.water_detail.get(&key).map_or(0, |d| d.cells.len())
            );
        }
        println!("{path}\t{}\t{:.1}\t{:.1}\t{info}", bytes.len(), median(dec), median(mesh));
    }
    Ok(())
}
