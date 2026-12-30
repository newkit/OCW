//! The gradient a rider meets on a package's stored route, metre by metre:
//! the path as the server builds it (rounded corners, junction surfaces,
//! bigger ways' ground), not the stored profiles.
//!
//! ```text
//! cargo run --release -p ocw-world --example ride-grades -- PKG ROUTE [FROM TO] [--over 0.25]
//! ```

use std::process::ExitCode;
use std::sync::Arc;

use ocw_world::package::WorldPackage;
use ocw_world::{RidePath, RoadNetwork, Track as _};

fn run() -> Result<(), String> {
    let mut over = 0.25f64;
    let mut pos = Vec::new();
    let mut a = std::env::args().skip(1);
    while let Some(x) = a.next() {
        if x == "--over" {
            over = a.next().and_then(|v| v.parse().ok()).ok_or("--over G")?;
        } else {
            pos.push(x);
        }
    }
    let [file, route, range @ ..] = &pos[..] else {
        return Err("usage: ride-grades PKG ROUTE [FROM TO] [--over G]".into());
    };
    let bytes = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
    let pkg = WorldPackage::from_bytes(&bytes).map_err(|e| format!("{file}: {e}"))?;
    let net = Arc::new(
        RoadNetwork::new(pkg.graph.clone().ok_or("no road graph")?).with_package_junctions(&pkg),
    );
    let Some(r) = pkg.route(route) else {
        let names: Vec<_> = pkg.routes.iter().map(|r| r.name.as_str()).collect();
        return Err(format!("no such route; {}", names.join(", ")));
    };
    let plan = Arc::new(r.resolve(&net).map_err(|e| format!("{route}: {e}"))?);
    let end = plan.length_m() - 5.0;
    let mut path = RidePath::on_route(net.clone(), plan, 0.0, 0);
    let num = |i: usize| range.get(i).and_then(|v| v.parse::<f64>().ok());
    let (from, to) = (num(0).unwrap_or(0.0), num(1).unwrap_or(end).min(end));
    let mut run: Option<(f64, f64, f64)> = None;
    let mut d = 0.0;
    while d <= to {
        path.extend(d, &mut |j| j.default);
        path.trim_behind(d);
        let q = path.sample(d);
        let on = path.locate(d);
        if d >= from {
            if range.len() == 2 {
                let (e, fwd, s) = on.unwrap_or((usize::MAX, true, 0.0));
                let name = (net.graph().edges.get(e)).and_then(|e| e.name.as_deref());
                let own = net
                    .graph()
                    .edges
                    .get(e)
                    .map_or(f64::NAN, |_| net.geometry(e).point_at(s)[1]);
                println!(
                    "{d:.0}\t{:.1}\t{:.1}\t{:.2}\t{:+.1} %\ton {e} {fwd} {s:.1}\town {own:.2}\t{}",
                    q.position[0],
                    q.position[2],
                    q.position[1],
                    q.grade * 100.0,
                    name.unwrap_or("-")
                );
            }
            if q.grade.abs() > over {
                let r = run.get_or_insert((d, d, q.grade));
                r.1 = d;
                if q.grade.abs() > r.2.abs() {
                    r.2 = q.grade;
                }
            } else if let Some((a, b, g)) = run.take() {
                let p = path.sample(0.5 * (a + b)).position;
                println!(
                    "over: {a:.0} - {b:.0} m, {:+.1} %, at {:.0},{:.0}",
                    g * 100.0,
                    p[0],
                    p[2]
                );
            }
        }
        d += 1.0;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
