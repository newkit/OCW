//! The gradient along one lap of a stored route, using the rider's path
//! with its rounded corners and junction surfaces (spec 4.3).
//!
//! Prints stretches over a grade fraction in either direction. A range
//! in metres also prints individual samples (one per 25 cm). The command
//! fails if the rider cannot reach a remaining step of the route.
//!
//! ```text
//! cargo run --release -p ocw-world --example ride-grades -- FILE ROUTE [FROM TO] [--over 0.30]
//! ```

use std::process::ExitCode;
use std::sync::Arc;

use ocw_world::{RidePath, RoadNetwork, RouteState, Segment, Track as _, WorldPackage};

const USAGE: &str = "usage: ride-grades FILE ROUTE [FROM TO] [--over FRACTION]";

fn number(s: &str) -> Result<f64, String> {
    s.parse::<f64>()
        .ok()
        .filter(|x| x.is_finite() && *x >= 0.0)
        .ok_or_else(|| format!("expected a finite nonnegative number, got {s}"))
}

struct Options {
    file: String,
    route: String,
    range: Option<(f64, f64)>,
    over: f64,
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut over = None;
    let mut pos = Vec::new();
    while let Some(x) = args.next() {
        if x == "--over" && over.is_none() {
            over = Some(number(&args.next().ok_or(USAGE)?)?);
        } else if x.starts_with("--") {
            return Err(USAGE.into());
        } else {
            pos.push(x);
        }
    }
    let [file, route, range @ ..] = &pos[..] else {
        return Err(USAGE.into());
    };
    let range = match range {
        [] => None,
        [a, b] => {
            let (a, b) = (number(a)?, number(b)?);
            if a > b {
                return Err("FROM must precede TO".into());
            }
            Some((a, b))
        }
        _ => return Err(USAGE.into()),
    };
    Ok(Options {
        file: file.clone(),
        route: route.clone(),
        range,
        over: over.unwrap_or(0.30),
    })
}

#[derive(Clone, Copy)]
struct Point {
    d: f64,
    grade: f64,
    at: [f64; 3],
}

struct Run {
    from: f64,
    to: f64,
    peak: Point,
}

impl Run {
    // Keep the peak itself. By the time the stretch ends, that part of
    // the path may already have been dropped.
    fn push(open: &mut Option<Self>, next: Option<Point>) -> Option<Self> {
        if let (Some(run), Some(q)) = (open.as_mut(), next)
            && q.grade.signum() == run.peak.grade.signum()
        {
            run.to = q.d;
            if q.grade.abs() > run.peak.grade.abs() {
                run.peak = q;
            }
            return None;
        }
        std::mem::replace(
            open,
            next.map(|peak| Self {
                from: peak.d,
                to: peak.d,
                peak,
            }),
        )
    }

    fn print(self) {
        println!(
            "over: {:.2} - {:.2} m, peak {:+.2} % at {:.2} m ({:.1}, {:.1})",
            self.from,
            self.to,
            self.peak.grade * 100.0,
            self.peak.d,
            self.peak.at[0],
            self.peak.at[2]
        );
    }
}

/// Follow the same steps as the rider. Distance along the drawn line
/// differs from route distance at bends and in U-turns. For free riding
/// the last edge can continue as far as the next vertex after the finish.
fn first_lap(path: &RidePath, d: f64) -> Result<bool, String> {
    if d > path.end_m() {
        // A step can stop shy of a junction. The path then stays shorter
        // than the plan even after extend, with a first-lap step pending.
        return match path.route_state() {
            Some(RouteState::On { lap: 0, .. } | RouteState::Off { lap: 0, .. }) => Err(format!(
                "path stopped before the finish at {:.2} m",
                path.end_m()
            )),
            Some(_) => Ok(false),
            None => Err("missing route".into()),
        };
    }
    let Some(progress) = path.route_progress(d) else {
        return Err("missing route".into());
    };
    if progress.lap > 0 || !progress.on_route && progress.finished {
        return Ok(false);
    }
    if !progress.on_route {
        return Err(format!("left the route at {d:.2} m"));
    }
    if progress.done_m < progress.length_m {
        return Ok(true);
    }
    // Include a sample exactly at the finish. The progress counter is
    // capped at the plan length, so check the offset on the final edge.
    Ok(
        match (path.plan().and_then(|p| p.steps.last()), path.locate(d)) {
            (Some(Segment::Edge { edge, to_m, .. }), Some((e, _, s))) => {
                e == *edge && (s - to_m).abs() < 1e-6
            }
            _ => true,
        },
    )
}

fn run() -> Result<(), String> {
    let Options {
        file,
        route,
        range,
        over,
    } = options(std::env::args().skip(1))?;
    let bytes = std::fs::read(&file).map_err(|e| format!("{file}: {e}"))?;
    let pkg = WorldPackage::from_bytes(&bytes).map_err(|e| format!("{file}: {e}"))?;
    let net = Arc::new(
        RoadNetwork::new(pkg.graph.clone().ok_or("no road graph")?).with_package_junctions(&pkg),
    );
    let Some(r) = pkg.route(&route) else {
        let names: Vec<_> = pkg.routes.iter().map(|r| r.name.as_str()).collect();
        return Err(format!(
            "no such route. Available routes: {}",
            names.join(", ")
        ));
    };
    let plan = Arc::new(r.resolve(&net).map_err(|e| format!("{route}: {e}"))?);
    let (from, to) = range.unwrap_or((0.0, f64::INFINITY));
    let mut path = RidePath::on_route(net.clone(), plan, 0.0, 0);
    let mut open = None;
    let mut d: f64 = 0.0;
    let mut sampled = false;
    while d <= to {
        path.extend(d, &mut |j| j.default);
        path.trim_behind(d);
        if !first_lap(&path, d)? {
            break;
        }
        if d < from {
            d = (d + 1.0).min(from);
            continue;
        }
        sampled = true;
        let q = path.sample(d);
        if range.is_some() {
            print!(
                "{d:.2}\t{:.1}\t{:.1}\t{:.2}\t{:+.2} %",
                q.position[0],
                q.position[2],
                q.position[1],
                q.grade * 100.0
            );
            if let Some((e, fwd, s)) = path.locate(d) {
                let edge = net.edge(e);
                let name = edge
                    .name
                    .as_deref()
                    .unwrap_or("-")
                    .replace(char::is_control, " ");
                let own = net.geometry(e).point_at(s)[1];
                print!(
                    "\ton {e} {fwd} {s:.2}\town {own:.2}\tw{} {name}",
                    edge.osm_way
                );
            }
            println!();
        }
        let next = (q.grade.abs() > over).then_some(Point {
            d,
            at: q.position,
            grade: q.grade,
        });
        if let Some(run) = Run::push(&mut open, next) {
            run.print();
        }
        d += 0.25;
    }
    if !sampled {
        return Err("range lies beyond the route".into());
    }
    if let Some(run) = open {
        run.print();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_lap_follows_the_ridden_path_through_turns_and_stops_at_the_finish() {
        use ocw_world::{
            RoutePlan, TurnReason,
            graph::RoadClass,
            junction::fixtures::{Road, graph},
        };
        let v = [[0., 0.], [50., 0.], [50., 90.], [100., 90.]];
        let lane = |a, b| Road::straight(&v, a, b, RoadClass::Secondary, 4.5, |_| 2.);
        let net = Arc::new(RoadNetwork::new(graph(
            &v,
            vec![lane(0, 1), lane(1, 2), lane(2, 3)],
        )));
        let edge = |edge, from_m, to_m| Segment::Edge { edge, from_m, to_m };
        let turn = Segment::Turnaround(TurnReason::Manual);
        for (name, steps, last) in [
            ("bend", vec![edge(0, 0., 50.), edge(1, 0., 25.)], 71.75),
            (
                "return",
                vec![edge(0, 0., 37.), turn, edge(0, 37., 16.)],
                71.25,
            ),
            ("straight", vec![edge(1, 1., 9.)], 8.),
            (
                "backwards",
                vec![edge(1, 80., 0.), edge(0, 50., 33.)],
                93.75,
            ),
        ] {
            let plan = Arc::new(RoutePlan::new(&net, name, steps, false).unwrap());
            let mut path = RidePath::on_route(net.clone(), plan, 0., 0);
            let mut d = 0.;
            while d <= last + 1. {
                path.extend(d, &mut |j| j.default);
                path.trim_behind(d);
                assert_eq!(first_lap(&path, d).unwrap(), d <= last, "{name} at {d}");
                d += 0.25;
            }
        }
    }

    #[test]
    fn a_partial_path_cannot_finish_the_report() {
        use ocw_world::{
            RoutePlan,
            graph::RoadClass,
            junction::fixtures::{Road, graph},
        };
        let v = [[0., 0.], [50., 0.], [100., 0.]];
        let lane = |a, b| Road::straight(&v, a, b, RoadClass::Secondary, 4.5, |_| 2.);
        let net = Arc::new(RoadNetwork::new(graph(&v, vec![lane(0, 1), lane(1, 2)])));
        let steps = (0..2)
            .map(|edge| Segment::Edge {
                edge,
                from_m: 0.,
                to_m: 50.,
            })
            .collect();
        let plan = Arc::new(RoutePlan::new(&net, "two legs", steps, false).unwrap());
        // A path for which extend made no progress would still contain
        // just the first step, as on Masca – Santiago del Teide.
        let mut path = RidePath::on_route(net, plan, 0., 0);
        let past = path.end_m() + 0.25;
        assert!(
            first_lap(&path, past)
                .unwrap_err()
                .contains("before the finish")
        );
        path.extend(past, &mut |j| j.default);
        assert!(first_lap(&path, past).unwrap());
        assert!(!first_lap(&path, 100.25).unwrap());
    }

    #[test]
    fn rejects_invalid_ranges_and_thresholds() {
        let parse = |s: &str| options(s.split_whitespace().map(str::to_owned));
        for bad in [
            "f r 5",
            "f r 2 1",
            "f r 0 x",
            "f r 0 2 3",
            "f r --over -1",
            "f r --over NaN",
            "f r --over inf",
            "f r --over",
            "f r --over 1 --over 2",
            "f r --bad",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let opts = parse("f r 20 20 --over 0.25").unwrap();
        assert_eq!(opts.range, Some((20.0, 20.0)));
        assert_eq!(opts.over, 0.25);
        assert_eq!(parse("f r").unwrap().over, 0.30);
    }

    #[test]
    fn a_summit_retains_both_sides_and_the_peaks_position() {
        let mut open = None;
        let p = |d, grade| {
            Some(Point {
                d,
                grade,
                at: [d, 0., 0.],
            })
        };
        for q in [p(0., 0.31), p(10., 0.46), p(500., 0.32)] {
            assert!(Run::push(&mut open, q).is_none());
        }
        let up = Run::push(&mut open, p(500.25, -0.4)).unwrap();
        assert_eq!((up.from, up.to, up.peak.at[0]), (0., 500., 10.));
        let down = Run::push(&mut open, None).unwrap();
        assert_eq!(down.peak.grade, -0.4);
        assert!(open.is_none());
    }
}
