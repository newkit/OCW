//! Where the road triangles of a package are (realism plan O3): per tile
//! and part (carriageway, verge, walls and lips, sidewalks, overlays), near
//! and far mesh, over the tiles around a place.
//!
//! ```text
//! cargo run -p ocw-render --release --example road-tris -- PKG X Z [RADIUS_TILES]
//! ```

use std::collections::BTreeMap;

use ocw_render::junction_mesh::PackageJunctions;
use ocw_render::package::{MeshArrays, tile_road_meshes};
use ocw_render::road_mesh::decode_b;
use ocw_world::WorldPackage;
use ocw_world::package::TileKey;

const KINDS: [&str; 6] = ["surface", "wall", "shoulder", "kerb", "sidewalk", "overlay"];

fn count(m: &MeshArrays, into: &mut BTreeMap<&'static str, usize>) {
    for t in m.indices.as_chunks::<3>().0 {
        let k = decode_b(m.uvs_b[t[0] as usize][0]).1;
        *into.entry(KINDS[usize::from(k).min(5)]).or_default() += 1;
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (p, x, z) = (
        &a[0],
        a[1].parse::<f32>().unwrap(),
        a[2].parse::<f32>().unwrap(),
    );
    let r: i32 = a.get(3).map_or(2, |r| r.parse().unwrap());
    let pkg = WorldPackage::from_bytes(&std::fs::read(p).expect("package")).expect("pkg");
    let size = pkg.tile_size_m;
    let pj = PackageJunctions::new(&pkg);
    let k0 = TileKey {
        x: (x / size).floor() as i32,
        z: (z / size).floor() as i32,
    };
    for ring in 0..=r {
        let (mut near, mut far, mut over) = (BTreeMap::new(), BTreeMap::new(), 0usize);
        let (mut bytes, mut secs) = ([0usize; 2], 0.0f64);
        let (mut strips, mut points, mut km, mut tiles) = (0, 0, 0.0f64, 0);
        for dz in -ring..=ring {
            for dx in -ring..=ring {
                if dx.abs().max(dz.abs()) != ring {
                    continue;
                }
                let key = TileKey {
                    x: k0.x + dx,
                    z: k0.z + dz,
                };
                let Some(tile) = pkg.tiles.get(&key) else {
                    continue;
                };
                tiles += 1;
                strips += tile.roads.len();
                for s in &tile.roads {
                    points += s.points.len();
                    km += s
                        .points
                        .windows(2)
                        .map(|w| f64::from(bevy::math::Vec3::from(w[0]).distance(w[1].into())))
                        .sum::<f64>()
                        / 1000.0;
                }
                let bridges = ocw_render::bridges::bridges_near(&pkg, key);
                let t0 = std::time::Instant::now();
                let m = tile_road_meshes(&pkg, tile, &bridges, None, pj.as_ref());
                secs += t0.elapsed().as_secs_f64();
                bytes[0] += m.roads.bytes();
                bytes[1] += m.far.bytes();
                count(&m.roads, &mut near);
                count(&m.far, &mut far);
                over += m.overlays.indices.len() / 3;
            }
        }
        let (n, f): (usize, usize) = (near.values().sum(), far.values().sum());
        println!(
            "ring {ring}: {tiles} tiles, {strips} strips, {points} points, {km:.1} km, built in {secs:.2} s\n  near {n} {near:?}, {:.1} MB\n  far {f} {far:?}, {:.1} MB\n  overlays {over}",
            bytes[0] as f64 / 1e6,
            bytes[1] as f64 / 1e6,
        );
    }
}
