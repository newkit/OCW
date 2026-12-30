//! review probe
use ocw_world::package::WorldPackage;
use ocw_world::road_clear::RoadSpace;
use ocw_world::water_detail::Surface;
fn main() {
    let p = std::env::args().nth(1).unwrap();
    let pkg = WorldPackage::from_bytes(&std::fs::read(&p).unwrap()).unwrap();
    let proj = pkg.projection();
    let size = f64::from(pkg.tile_size_m);
    let ll = |x: f64, z: f64| { let l = proj.unproject([x, z]); format!("{:.5},{:.5} ({x:.0},{z:.0})", l.0, l.1) };
    let mut gaps: Vec<(f64, String)> = vec![];
    let mut runs = vec![];
    for (key, lines) in &pkg.look.water_lines.as_ref().unwrap().tiles {
        let Some(d) = pkg.look.water_detail.get(key) else { continue };
        for (id, l) in lines.iter().enumerate() {
            let is = |j: usize| d.replaced.contains(&[id as u32, j as u32]);
            let mut last: Option<(f64, usize)> = None;
            let mut s = 0.; let mut from = 0.;
            for j in 0..l.points.len() - 1 {
                let (a, b) = (l.points[j], l.points[j + 1]);
                let len = f64::from((a[0] - b[0]).hypot(a[2] - b[2]));
                if is(j) {
                    if j == 0 || !is(j - 1) { from = s; if let Some((e, _)) = last { gaps.push((s - e, ll(a[0].into(), a[2].into()))); } }
                    if j + 2 == l.points.len() || !is(j + 1) { last = Some((s + len, j)); runs.push(s + len - from); }
                }
                s += len;
            }
        }
    }
    gaps.sort_by(|a, b| a.0.total_cmp(&b.0));
    let c = |v: f64| gaps.iter().filter(|g| g.0 <= v).count();
    println!("runs {} gaps between runs of one line: {} (<=6m {}, <=11m {}, <=20m {}, <=40m {})", runs.len(), gaps.len(), c(6.), c(11.), c(20.), c(40.));
    for g in gaps.iter().take(25) { println!("  gap {:.1} at {}", g.0, g.1); }
    runs.sort_by(f64::total_cmp);
    println!("run lengths: median {:.0}, <30 {}, <50 {}, 50-60 {}", runs[runs.len() / 2], runs.iter().filter(|r| **r < 30.).count(), runs.iter().filter(|r| **r < 49.9).count(), runs.iter().filter(|r| **r >= 49.9 && **r < 60.).count());
    let (mut lip, mut tilt, mut steep, mut close, mut cut) = (vec![], vec![], vec![], vec![], vec![]);
    let (mut bytes, mut faces, mut verts, mut maxb) = (0, 0, 0, 0);
    for (key, d) in &pkg.look.water_detail {
        let o = key.origin(size);
        let space = RoadSpace::for_structures(&pkg, *key);
        bytes += d.bytes(); verts += d.vertices.len(); maxb = maxb.max(d.bytes());
        let mut seen = std::collections::BTreeSet::new();
        for f in d.cells.values().flat_map(|c| &c.faces) {
            faces += 1;
            if f.surface == Surface::Bank { continue; }
            let v = f.indices.map(|i| d.vertices[i as usize]);
            if f.surface == Surface::Stream {
                let e = |i: usize, j: usize| [v[j].bed[0] - v[i].bed[0], v[j].level - v[i].level, v[j].bed[2] - v[i].bed[2]];
                let (a, b) = (e(0, 1), e(0, 2));
                let n = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
                let area = 0.5 * n[1].abs();
                if area > 0.05 {
                    let w = [v[0].flow[0] + v[1].flow[0] + v[2].flow[0], v[0].flow[1] + v[1].flow[1] + v[2].flow[1]];
                    let s = w[0].hypot(w[1]);
                    if s > 1e-4 {
                        // cross-stream slope
                        let r = [-w[1] / s, w[0] / s];
                        let g = [-n[0] / n[1], -n[2] / n[1]];
                        let cross = (g[0] * r[0] + g[1] * r[1]).abs();
                        let along = (g[0] * w[0] + g[1] * w[1]) / s;
                        let at = ll(o[0] + f64::from(v[0].bed[0]), o[1] + f64::from(v[0].bed[2]));
                        tilt.push((f64::from(cross), at.clone())); steep.push((f64::from(along), at));
                    }
                }
            }
            for i in f.indices {
                if !seen.insert(i) { continue; }
                let v = d.vertices[i as usize];
                let (x, z) = (o[0] + f64::from(v.bed[0]), o[1] + f64::from(v.bed[2]));
                let Some(h) = pkg.surface_height(x, z) else { continue };
                if v.shore_m.abs() < 0.02 { lip.push((f64::from(v.level) - h, ll(x, z))); }
                cut.push((h - f64::from(v.level), ll(x, z)));
                if space.near([x, z], 1.0) { close.push((0., ll(x, z))); }
            }
        }
    }
    println!("detail {} bytes raw, {verts} vertices, {faces} faces, max tile {maxb}; resident {}", bytes, pkg.look.water_detail.values().map(|d| d.resident_bytes()).sum::<u64>());
    for (n, mut v) in [("water edge over ground", lip), ("cross tilt", tilt), ("along slope up(+)", steep), ("water below ground", cut)] {
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        let q = |t: f64| v.get((v.len() as f64 * t) as usize).map_or(0., |x| x.0);
        println!("{n}: n {} max {:.2} p99.9 {:.2} p99 {:.2} p95 {:.2} median {:.2}", v.len(), q(0.), q(0.001), q(0.01), q(0.05), q(0.5));
        let mut shown: Vec<&String> = vec![];
        for x in &v { if shown.len() >= 8 { break; } if shown.iter().any(|s| s[..15] == x.1[..15]) { continue; } shown.push(&x.1); println!("   {:.2} {}", x.0, x.1); }
    }
    println!("water vertices within 1 m of a road surface or place: {}", close.len());
    for c in close.iter().take(5) { println!("   {}", c.1); }
    let mut pkg = pkg;
    let all = pkg.to_bytes().len();
    let d = std::mem::take(&mut pkg.look.water_detail);
    let none = pkg.to_bytes().len();
    println!("package {all} bytes, without WDET {none}: +{} ({:.1} %) in {} tiles", all - none, 100. * (all - none) as f64 / none as f64, d.len());
    let mut e: Vec<_> = d.values().map(|t| (t.vertices.len(), t.cells.len(), t.cells.values().map(|c| c.faces.len()).sum::<usize>())).collect();
    e.sort_unstable();
    println!("largest tiles (vertices, cells, faces): {:?}; median {:?}", &e[e.len().saturating_sub(4)..], e[e.len() / 2]);
}
