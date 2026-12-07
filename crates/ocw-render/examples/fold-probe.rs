//! Which road strips of a tile draw folded carriageway (down-facing,
//! culled triangles; spec 4.8.10 W2b (7)), with their places – for finding
//! the cause of a fold the `road_holes` test reports.
//!
//! ```text
//! cargo run -p ocw-render --release --example fold-probe -- PKG.ocwpkg [TX TZ]
//! ```

use ocw_render::junction_mesh::PackageJunctions;
use ocw_render::package::tile_road_meshes;
use ocw_render::road_holes::inverted_area_m2;
use ocw_world::WorldPackage;
use ocw_world::package::TileKey;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if let [p] = &a[..] {
        // Every tile: those that draw folded carriageway.
        let pkg = WorldPackage::from_bytes(&std::fs::read(p).expect("package")).expect("pkg");
        let junctions = PackageJunctions::new(&pkg);
        let mut total = 0.0;
        for (key, tile) in &pkg.tiles {
            let near = ocw_render::bridges::bridges_near(&pkg, *key);
            let m = tile_road_meshes(&pkg, tile, &near, None, junctions.as_ref());
            let inv = inverted_area_m2(&m.roads, &[0]);
            total += inv;
            if inv > 0.05 {
                println!("tile {} {}: folded {inv:.2} m²", key.x, key.z);
            }
        }
        println!("folded in all: {total:.2} m²");
        return;
    }
    let [p, x, z] = &a[..] else {
        panic!("usage: fold-probe PKG [TX TZ]");
    };
    let pkg = WorldPackage::from_bytes(&std::fs::read(p).expect("package")).expect("pkg");
    let key = TileKey {
        x: x.parse().expect("tx"),
        z: z.parse().expect("tz"),
    };
    let junctions = PackageJunctions::new(&pkg);
    let tile = pkg.tiles.get(&key).expect("tile");
    let near = ocw_render::bridges::bridges_near(&pkg, key);
    let all = tile_road_meshes(&pkg, tile, &near, None, junctions.as_ref());
    println!(
        "tile {},{}: {} strips, folded {:.1} m²",
        key.x,
        key.z,
        tile.roads.len(),
        inverted_area_m2(&all.roads, &[0])
    );
    for (i, s) in tile.roads.iter().enumerate() {
        let mut one = tile.clone();
        one.roads = vec![s.clone()];
        let m = tile_road_meshes(&pkg, &one, &near, None, junctions.as_ref());
        let inv = inverted_area_m2(&m.roads, &[0]);
        if inv > 0.5 {
            let p0 = s.points[0];
            let p1 = s.points[s.points.len() - 1];
            println!(
                "strip {i}: {:?} {:.1} m, {} points ({:.1}, {:.1}) – ({:.1}, {:.1}), folded {inv:.1} m²",
                s.class,
                s.width_m,
                s.points.len(),
                p0[0],
                p0[2],
                p1[0],
                p1[2]
            );
            if let (Some(pj), Some(g)) = (junctions.as_ref(), pkg.graph.as_ref()) {
                let ei = pj.strip_edges(g, key, std::slice::from_ref(s))[0];
                if let Some(ei) = ei {
                    let e = &g.edges[ei];
                    let (a, b) = (g.vertices[e.from.0 as usize], g.vertices[e.to.0 as usize]);
                    println!(
                        "edge {ei} way {} {:?} {:.1} m, {} points, from {} ({:.1},{:.1}) to {} ({:.1},{:.1}), side path {}",
                        e.osm_way,
                        e.class,
                        e.length_m(),
                        e.points.len(),
                        e.from.0,
                        a[0],
                        a[1],
                        e.to.0,
                        b[0],
                        b[1],
                        pj.set.side_paths()[ei]
                    );
                    let sl: f32 = s
                        .points
                        .windows(2)
                        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][2] - w[0][2]))
                        .sum();
                    println!("  strip length {sl:.1} m; edge points:");
                    for q in &e.points {
                        print!("({:.1},{:.1}) ", q[0], q[1]);
                    }
                    println!();
                    for (k, end) in pj.set.ends(g, ei).iter().enumerate() {
                        match end {
                            Some(ocw_world::junction::EndRule::Patch(p, i)) => {
                                let arm = &p.arms[*i];
                                println!("    through {:?}, plan {}", p.through, p.by_plan);
                                for a in &p.arms {
                                    let e = &g.edges[a.edge];
                                    let o = a.origin;
                                    println!(
                                        "    arm edge {} {:?} half {:.2} mouth {:.1} origin ({:.1},{:.1}) dir ({:.2},{:.2}) len {:.1}",
                                        a.edge,
                                        e.class,
                                        a.half,
                                        a.mouth_m,
                                        o[0],
                                        o[1],
                                        a.dir[0],
                                        a.dir[1],
                                        a.len
                                    );
                                }
                                println!(
                                    "  end {k}: patch at {} ({} members, {} arms), arm edge {} mouth {:.1} m, past {:.1} m, blend {:.1}",
                                    p.vertex,
                                    p.members.len(),
                                    p.arms.len(),
                                    arm.edge,
                                    arm.mouth_m,
                                    pj.set.past_m(g, p, *i),
                                    arm.blend_m
                                );
                                println!(
                                    "    at_from {} s_edge(mouth) {:.1} row ({:.1},{:.1},{:.2}) ({:.1},{:.1},{:.2}) past steps {:?}",
                                    arm.at_from,
                                    arm.s_edge(arm.mouth_m),
                                    arm.row[0][0],
                                    arm.row[0][2],
                                    arm.row[0][1],
                                    arm.row[1][0],
                                    arm.row[1][2],
                                    arm.row[1][1],
                                    pj.set.past_steps(g, p, *i)
                                );
                                for st in pj.set.past_steps(g, p, *i) {
                                    let r = pj.set.past_row(g, p, *i, st);
                                    println!(
                                        "    past {st:.1}: ({:.1},{:.1},{:.2}) ({:.1},{:.1},{:.2})",
                                        r[0][0], r[0][2], r[0][1], r[1][0], r[1][2], r[1][1]
                                    );
                                }
                            }
                            Some(_) => println!("  end {k}: other rule"),
                            None => println!("  end {k}: none"),
                        }
                    }
                    if let Some(sh) = pj.set.shape_strip(g, ei, &s.points, s.width_m / 2.0) {
                        println!("  shaped: {} points", sh.points.len());
                        for (q, r) in sh.points.iter().zip(&sh.rows).take(40) {
                            print!(
                                "<{:.1},{:.1} | {:.1},{:.1},{:.2} / {:.1},{:.1},{:.2}> ",
                                q[0], q[2], r[0][0], r[0][2], r[0][1], r[1][0], r[1][2], r[1][1]
                            );
                        }
                        println!();
                    }
                } else {
                    println!("no edge matched");
                }
            }
            // The folded triangles' centres, in runs along the strip.
            let mut last: Option<(f32, f32)> = None;
            for t in m.roads.indices.as_chunks::<3>().0 {
                let v = t.map(|i| m.roads.positions[i as usize]);
                let d = (v[1][0] - v[0][0]) * (v[2][2] - v[0][2])
                    - (v[1][2] - v[0][2]) * (v[2][0] - v[0][0]);
                let (_, kind, _) = ocw_render::road_mesh::decode_b(m.roads.uvs_b[t[0] as usize][0]);
                if kind == 0 && d > 0.0 {
                    let c = (
                        (v[0][0] + v[1][0] + v[2][0]) / 3.0,
                        (v[0][2] + v[1][2] + v[2][2]) / 3.0,
                    );
                    if last.is_none_or(|l| (l.0 - c.0).hypot(l.1 - c.1) > 4.0) {
                        print!(
                            "[fold {:.1},{:.1} {:.2} m² y {:.2}/{:.2}/{:.2}] ",
                            c.0,
                            c.1,
                            d / 2.0,
                            v[0][1],
                            v[1][1],
                            v[2][1]
                        );
                        last = Some(c);
                    }
                }
            }
            println!();
            for w in s.points.windows(2).take(400) {
                let d = ((w[1][0] - w[0][0]).powi(2) + (w[1][2] - w[0][2]).powi(2)).sqrt();
                print!("({:.1},{:.1},{:.2} d{:.1}) ", w[0][0], w[0][2], w[0][1], d);
            }
            println!();
        }
    }
}
