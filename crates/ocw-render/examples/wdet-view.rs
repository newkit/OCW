//! Cameras for places at the water: `NAME X Z SNAP_M MIN_M MAX_M` on stdin.
use std::io::BufRead;

use ocw_world::package::WorldPackage;

fn main() -> Result<(), String> {
    let path = std::env::args().nth(1).ok_or("package")?;
    let pkg = WorldPackage::from_bytes(&std::fs::read(&path).map_err(|e| e.to_string())?)?;
    let g = pkg.graph.as_deref().ok_or("no graph")?;
    for l in std::io::stdin().lock().lines() {
        let l = l.map_err(|e| e.to_string())?;
        let w: Vec<&str> = l.split_whitespace().collect();
        let v: Vec<f64> = w[1..].iter().map(|t| t.parse().expect("number")).collect();
        let mut t = [v[0], v[1]];
        let mut water = String::from("-");
        if v[2] > 0. {
            let mut best = v[2];
            for (k, lines) in &pkg.look.water_lines.as_ref().ok_or("no WATR")?.tiles {
                for (i, l) in lines.iter().enumerate() {
                    for (j, p) in l.points.iter().enumerate() {
                        let q = [f64::from(p[0]), f64::from(p[2])];
                        let d = (q[0] - v[0]).hypot(q[1] - v[1]);
                        if d < best {
                            best = d;
                            t = q;
                            let e = l.points[(j + 4).min(l.points.len() - 1)];
                            let run = f64::from((e[0] - p[0]).hypot(e[2] - p[2])).max(0.1);
                            let det = pkg
                                .look
                                .water_detail
                                .get(k)
                                .is_some_and(|d| d.replaced.contains(&[i as u32, j as u32]));
                            water = format!(
                                "tile {},{} line {i}/{j} width {} fall {:.1}% detailed {det}",
                                k.x,
                                k.z,
                                p[3],
                                100. * f64::from(p[1] - e[1]) / run
                            );
                        }
                    }
                }
            }
        }
        let y = pkg.surface_height(t[0], t[1]).unwrap_or(0.);
        // The road whose nearest usable point is closest to MIN_M away.
        let mut best: Option<(f64, [f64; 3], String)> = None;
        for e in g.edges.iter().filter(|e| !e.tunnel) {
            for p in &e.points {
                let d = (p[0] - t[0]).hypot(p[1] - t[1]);
                if d < v[3] || d > v[4] {
                    continue;
                }
                let h = pkg.surface_height(p[0], p[1]).unwrap_or(0.);
                let score = d + 2. * (h - y).abs();
                if best.as_ref().is_none_or(|b| score < b.0) {
                    best = Some((
                        score,
                        [p[0], h, p[1]],
                        format!(
                            "{:?} {} d {d:.0}",
                            e.class,
                            e.name.clone().unwrap_or_default()
                        ),
                    ));
                }
            }
        }
        let Some((_, p, what)) = best else {
            println!("{}\tNO ROAD\t{water}", w[0]);
            continue;
        };
        let (dx, dz) = (t[0] - p[0], t[1] - p[2]);
        let d = dx.hypot(dz);
        let head = dx.atan2(-dz).to_degrees().rem_euclid(360.);
        let eye = p[1] + 2.;
        println!(
            "{}\t{:.1} {:.1} {:.1} {head:.0} {:.0}\t{:.1} {:.1} {:.1} {head:.0} -50\t{:.0},{:.0}\t{water}\t{what}\ttarget {:.0},{y:.1},{:.0}",
            w[0],
            p[0],
            eye,
            p[2],
            ((y - eye) / d).atan().to_degrees().max(-35.),
            t[0] - dx / d * 22.,
            y + 28.,
            t[1] - dz / d * 22.,
            p[0],
            p[2],
            t[0],
            t[1]
        );
    }
    Ok(())
}
