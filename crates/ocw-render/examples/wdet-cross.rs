//! Where streams cross roads near X,Z: PKG X Z R.
use ocw_world::package::WorldPackage;

fn hit(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Option<[f64; 2]> {
    let (r, s) = ([b[0] - a[0], b[1] - a[1]], [d[0] - c[0], d[1] - c[1]]);
    let k = r[0] * s[1] - r[1] * s[0];
    let q = [c[0] - a[0], c[1] - a[1]];
    let (t, u) = (
        (q[0] * s[1] - q[1] * s[0]) / k,
        (q[0] * r[1] - q[1] * r[0]) / k,
    );
    ((0. ..=1.).contains(&t) && (0. ..=1.).contains(&u)).then(|| [a[0] + r[0] * t, a[1] + r[1] * t])
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let pkg = WorldPackage::from_bytes(&std::fs::read(&a[0]).unwrap()).unwrap();
    let v: Vec<f64> = a[1..].iter().map(|t| t.parse().unwrap()).collect();
    let g = pkg.graph.as_deref().unwrap();
    let proj = pkg.projection();
    let mut n = 0;
    for l in pkg
        .look
        .water_lines
        .as_ref()
        .unwrap()
        .tiles
        .values()
        .flatten()
    {
        for w in l.points.windows(2) {
            let p = [f64::from(w[0][0]), f64::from(w[0][2])];
            let q = [f64::from(w[1][0]), f64::from(w[1][2])];
            for e in &g.edges {
                for s in e.points.windows(2) {
                    if (s[0][0] - p[0]).abs() > 300. || (s[0][1] - p[1]).abs() > 300. {
                        continue;
                    }
                    if let Some(x) = hit(p, q, s[0], s[1]) {
                        n += 1;
                        let d = (x[0] - v[0]).hypot(x[1] - v[1]);
                        if d < v[2] {
                            let ll = proj.unproject(x);
                            let y = pkg.surface_height(x[0], x[1]).unwrap_or(0.);
                            println!(
                                "{d:.0} m\t{:.0},{y:.1},{:.0}\t{:.5},{:.5}\twater level {:.1} width {}\t{:?} {} width {} bridge {} tunnel {} way {}",
                                x[0],
                                x[1],
                                ll.0,
                                ll.1,
                                w[0][1],
                                w[0][3],
                                e.class,
                                e.name.clone().unwrap_or_default(),
                                e.width_m,
                                e.bridge,
                                e.tunnel,
                                e.osm_way
                            );
                        }
                    }
                }
            }
        }
    }
    println!("{n} crossings in all");
}
