//! The riding line of a world package's roads (spec 5.2.1 *Riding line*):
//! the driving side, and per road the class, width, one-way and the line
//! autodrive and bots ride; `--find` lists long roads of one kind (for
//! test scenes: a two-lane road, a narrow lane, a one-way street, a cycle
//! path) with their middle as a free-ride start.
//!
//! ```text
//! cargo run --release -p ocw-world --example line-probe -- PKG [X,Z …] [--find two-lane|narrow|one-way|cycle] [--class Residential] [--min-len M] [--limit N]
//! ```

use std::process::ExitCode;

use ocw_world::graph::{Edge, Oneway, RoadClass};
use ocw_world::package::WorldPackage;
use ocw_world::riding_line::{RoadLayout, WayKind};

fn kind_of(e: &Edge) -> &'static str {
    let l = RoadLayout::of_edge(e, false);
    match l.kind {
        WayKind::CyclePath { .. } => "cycle",
        WayKind::Road { one_way: true } => "one-way",
        WayKind::Road { one_way: false } if e.width_m >= 5.5 => "two-lane",
        WayKind::Road { .. } => "narrow",
        WayKind::None => "none",
    }
}

fn middle(e: &Edge) -> [f64; 2] {
    let total = e.length_m();
    let mut left = total / 2.0;
    for w in e.points.windows(2) {
        let len = ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
        if left <= len && len > 0.0 {
            let t = left / len;
            return [
                w[0][0] + (w[1][0] - w[0][0]) * t,
                w[0][1] + (w[1][1] - w[0][1]) * t,
            ];
        }
        left -= len;
    }
    e.points[0]
}

fn distance_to(e: &Edge, p: [f64; 2]) -> f64 {
    e.points
        .windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let len2 = (d[0] * d[0] + d[1] * d[1]).max(1e-12);
            let t = (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / len2).clamp(0.0, 1.0);
            ((a[0] + d[0] * t - p[0]).powi(2) + (a[1] + d[1] * t - p[1]).powi(2)).sqrt()
        })
        .fold(f64::INFINITY, f64::min)
}

fn row(e: &Edge, keep_left: bool) -> String {
    let at = middle(e);
    format!(
        "{:<8} {:?} {:.1} m {:?} len {:.0} m line {:+.2} m, middle {:.0},{:.0} {}",
        kind_of(e),
        e.class,
        e.width_m,
        e.oneway,
        e.length_m(),
        RoadLayout::of_edge(e, keep_left).line(),
        at[0],
        at[1],
        e.name.as_deref().unwrap_or("")
    )
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("usage: line-probe PKG [X,Z …] [--find KIND] [--min-len M] [--limit N]");
        return ExitCode::from(2);
    };
    let (mut find, mut min_len, mut limit) = (None::<String>, 300.0f64, 20usize);
    let mut class: Option<String> = None;
    let mut points: Vec<[f64; 2]> = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--find" => find = args.next(),
            "--class" => class = args.next(),
            "--min-len" => min_len = args.next().and_then(|v| v.parse().ok()).unwrap_or(min_len),
            "--limit" => limit = args.next().and_then(|v| v.parse().ok()).unwrap_or(limit),
            _ => {
                let v: Vec<f64> = a.split(',').filter_map(|s| s.parse().ok()).collect();
                if v.len() == 2 {
                    points.push([v[0], v[1]]);
                }
            }
        }
    }
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let pkg = match WorldPackage::from_bytes(&bytes) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let keep_left = ocw_world::traffic::drives_left(&pkg);
    println!(
        "package {path}: time zone {:?}, {} traffic",
        pkg.time_zone,
        if keep_left { "left-hand" } else { "right-hand" }
    );
    let Some(graph) = &pkg.graph else {
        eprintln!("no road graph");
        return ExitCode::FAILURE;
    };
    for p in &points {
        println!("near {:.0},{:.0}:", p[0], p[1]);
        let mut near: Vec<(f64, &Edge)> = graph
            .edges
            .iter()
            .map(|e| (distance_to(e, *p), e))
            .filter(|(d, _)| *d < 40.0)
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (d, e) in near {
            println!("  {d:5.1} m  {}", row(e, keep_left));
        }
    }
    if let Some(kind) = find {
        let mut hits: Vec<&Edge> = graph
            .edges
            .iter()
            .filter(|e| kind_of(e) == kind && e.length_m() >= min_len)
            .filter(|e| !e.tunnel && !e.bridge)
            .filter(|e| {
                class
                    .as_ref()
                    .is_none_or(|c| format!("{:?}", e.class) == *c)
            })
            .filter(|e| {
                kind != "one-way" || e.oneway == Oneway::Forward || e.oneway == Oneway::Backward
            })
            .filter(|e| {
                kind != "two-lane"
                    || matches!(
                        e.class,
                        RoadClass::Secondary | RoadClass::Tertiary | RoadClass::Primary
                    )
            })
            .collect();
        hits.sort_by(|a, b| b.length_m().total_cmp(&a.length_m()));
        println!(
            "{} roads of kind {kind} at least {min_len:.0} m long:",
            hits.len()
        );
        for e in hits.into_iter().take(limit) {
            println!("  {}", row(e, keep_left));
        }
    }
    ExitCode::SUCCESS
}
