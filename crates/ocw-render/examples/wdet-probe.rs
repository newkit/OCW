//! Lists the detailed water of a package (section WDET): runs, ends, ponds.
use std::collections::BTreeMap;

use ocw_world::package::WorldPackage;
use ocw_world::road_clear::RoadSpace;
use ocw_world::water_detail::Surface;

fn main() -> Result<(), String> {
    let path = std::env::args().nth(1).ok_or("package")?;
    let pkg = WorldPackage::from_bytes(&std::fs::read(&path).map_err(|e| e.to_string())?)?;
    let proj = pkg.projection();
    let size = f64::from(pkg.tile_size_m);
    let (mut all, mut done) = (0f64, 0f64);
    let mut ends: BTreeMap<&str, usize> = BTreeMap::new();
    let mut near: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut lines_n, mut runs_n) = (0, 0);
    if let Some(w) = &pkg.look.water_lines {
        for (key, lines) in &w.tiles {
            let roads = RoadSpace::for_tile(&pkg, *key);
            let o = key.origin(size);
            let d = pkg.look.water_detail.get(key);
            for (id, l) in lines.iter().enumerate() {
                lines_n += 1;
                let n = l.points.len() - 1;
                let is = |j: usize| d.is_some_and(|d| d.replaced.contains(&[id as u32, j as u32]));
                let len = |j: usize| {
                    let (a, b) = (l.points[j], l.points[j + 1]);
                    f64::from((a[0] - b[0]).hypot(a[2] - b[2]))
                };
                let end = |k: usize, open: bool| -> &'static str {
                    if !open {
                        return "line-end";
                    }
                    let p = l.points[k];
                    let (x, z) = (f64::from(p[0]), f64::from(p[2]));
                    let b = (x - o[0])
                        .min(z - o[1])
                        .min(o[0] + size - x)
                        .min(o[1] + size - z);
                    if b < 15. {
                        "plain:tile-border"
                    } else if roads.near([x, z], 12.) {
                        "plain:road"
                    } else {
                        "plain:other"
                    }
                };
                let mut j = 0;
                while j < n {
                    let s = j;
                    let mut m = 0.;
                    while j < n && is(j) {
                        m += len(j);
                        all += len(j);
                        j += 1;
                    }
                    if j > s {
                        runs_n += 1;
                        done += m;
                        let (a, b, c) = (l.points[s], l.points[j], l.points[(s + j) / 2]);
                        let (e0, e1) = (end(s, s > 0), end(j, j < n));
                        *ends.entry(e0).or_default() += 1;
                        *ends.entry(e1).or_default() += 1;
                        let ll = |p: [f32; 4]| proj.unproject([f64::from(p[0]), f64::from(p[2])]);
                        let road = roads
                            .nearest([f64::from(c[0]), f64::from(c[2])])
                            .map_or(99., |r| r.1);
                        println!(
                            "run\t{},{}\t{id}\t{s}-{j}\t{m:.0}\t{:.1}\t{:.1}\t{e0}\t{e1}\t{:.0},{:.0},{:.0}\t{:.0},{:.0},{:.0}\t{:.0},{:.0},{:.0}\t{:.5},{:.5}\t{road:.1}",
                            key.x,
                            key.z,
                            c[3],
                            100. * f64::from(a[1] - b[1]) / m,
                            a[0],
                            a[1],
                            a[2],
                            c[0],
                            c[1],
                            c[2],
                            b[0],
                            b[1],
                            b[2],
                            ll(c).0,
                            ll(c).1
                        );
                    } else {
                        all += len(j);
                        j += 1;
                    }
                }
                // Plain and detailed centres on a road at its height.
                for p in &l.points {
                    let y = f64::from(p[1]);
                    if let Some(h) = roads.carriageway_hit(
                        [f64::from(p[0]), f64::from(p[2])],
                        f64::from(p[3]) / 2. + 1.5,
                        y - 1.,
                        y + 2.5,
                        &|_| false,
                    ) {
                        let e = h.edge_m - f64::from(p[3]) / 2.;
                        *near
                            .entry(if e < 0. {
                                "line point: water under/over carriageway edge"
                            } else {
                                "line point: water within 1.5 m"
                            })
                            .or_default() += 1;
                    }
                }
            }
        }
    }
    let mut ponds = 0;
    for (key, d) in &pkg.look.water_detail {
        let roads = RoadSpace::for_tile(&pkg, *key);
        let o = key.origin(size);
        let mut p: BTreeMap<i64, Vec<[f64; 3]>> = BTreeMap::new();
        let mut worst: BTreeMap<&str, ([f64; 2], f64)> = BTreeMap::new();
        for c in d.cells.values() {
            for f in c.faces.iter().filter(|f| f.surface != Surface::Bank) {
                let v = f.indices.map(|i| d.vertices[i as usize]);
                let m = [
                    o[0] + v.iter().map(|v| f64::from(v.bed[0])).sum::<f64>() / 3.,
                    v.iter().map(|v| f64::from(v.level)).sum::<f64>() / 3.,
                    o[1] + v.iter().map(|v| f64::from(v.bed[2])).sum::<f64>() / 3.,
                ];
                let k = if f.surface == Surface::Pond {
                    "pond"
                } else {
                    "stream"
                };
                if f.surface == Surface::Pond {
                    p.entry((m[1] * 20.).round() as i64).or_default().push(m);
                }
                if let Some(h) =
                    roads.carriageway_hit([m[0], m[2]], 3., m[1] - 1., m[1] + 3., &|_| false)
                {
                    let b = if h.edge_m < 0. {
                        "detail face ON carriageway"
                    } else if h.edge_m < 1. {
                        "detail face < 1 m"
                    } else {
                        "detail face 1-3 m"
                    };
                    *near.entry(b).or_default() += 1;
                    let w = worst.entry(k).or_insert(([m[0], m[2]], h.edge_m));
                    if h.edge_m < w.1 {
                        *w = ([m[0], m[2]], h.edge_m);
                    }
                }
            }
        }
        for (_, v) in p {
            ponds += 1;
            let n = v.len() as f64;
            let c = v.iter().fold([0.; 3], |a, b| {
                [a[0] + b[0] / n, a[1] + b[1] / n, a[2] + b[2] / n]
            });
            let ll = proj.unproject([c[0], c[2]]);
            println!(
                "pond\t{},{}\t{:.0},{:.1},{:.0}\t{:.5},{:.5}\t{} faces",
                key.x,
                key.z,
                c[0],
                c[1],
                c[2],
                ll.0,
                ll.1,
                v.len()
            );
        }
        println!(
            "tile\t{},{}\t{}\t{} cells\t{} vertices\t{} spans\t{worst:?}",
            key.x,
            key.z,
            d.bytes(),
            d.cells.len(),
            d.vertices.len(),
            d.replaced.len()
        );
    }
    println!(
        "total\tlines {lines_n}, {:.1} km, detailed {:.1} km in {runs_n} runs, ponds(levels) {ponds}, tiles {}",
        all / 1000.,
        done / 1000.,
        pkg.look.water_detail.len()
    );
    println!(
        "total\tends {ends:?}\ntotal\tnear {near:?}\ntotal\torigin {:?}",
        proj.origin()
    );
    Ok(())
}
