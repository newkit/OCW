//! `world-builder steep-roads` and the build's own list: every rideable way
//! steeper than 30 % as it is ridden, with its reason (spec 4.3 *Steep
//! roads are listed with their reason*, [`ocw_worldgen::steep_roads`]).

use std::io::Write as _;
use std::path::Path;

use ocw_world::geo::Projection;
use ocw_world::graph::RoadGraph;
use ocw_world::{RoadNetwork, WorldPackage};
use ocw_worldgen::lint::{Case, LintReport, Place};
use ocw_worldgen::profile::grade_limit;
use ocw_worldgen::steep_roads::{self, Reason, Steep};
use ocw_worldgen::surface_solve::point_along;

/// The elevation model at a local point, for the threads of the search.
pub type Ground<'a> = Option<&'a (dyn Fn([f64; 2]) -> Option<f64> + Sync)>;

/// The road network of a package or a region's solved roads as it is
/// ridden: with its junction surfaces, stored places and tunnels.
fn network(pkg: &WorldPackage) -> Option<RoadNetwork> {
    Some(RoadNetwork::new(pkg.graph.clone()?).with_package_junctions(pkg))
}

fn line(net: &RoadNetwork, s: &Steep, proj: &Projection) -> String {
    let e = net.edge(s.edge);
    let (lat, lon) = proj.unproject(point_along(&e.points, s.at_m));
    format!(
        "{:+.1} % ({}, profile {:+.1} %{}): w{} {:?}{} edge {} at {:.0} – {:.0} of {:.0} m, {lat:.5},{lon:.5}",
        s.grade * 100.0,
        s.reason.name(),
        s.profile * 100.0,
        s.ground
            .map_or(String::new(), |g| format!(", ground {:+.1} %", g * 100.0)),
        e.osm_way,
        e.class,
        e.name.as_deref().map_or(String::new(), |n| format!(" {n}")),
        s.edge,
        s.from_m,
        s.to_m,
        e.length_m()
    )
}

/// The summary and, per reason, the steepest few roads with a grade limit.
fn print(net: &RoadNetwork, found: &[Steep], proj: &Projection) {
    println!("{}", steep_roads::summary(net, found));
    for r in Reason::ALL {
        let mut v: Vec<&Steep> = found
            .iter()
            .filter(|s| s.reason == r)
            .filter(|s| {
                r == Reason::SurfaceStep || grade_limit(net.edge(s.edge).class).is_some()
            })
            .collect();
        v.sort_by(|a, b| b.grade.abs().total_cmp(&a.grade.abs()));
        for s in v.into_iter().take(5) {
            println!("  steep {}", line(net, s, proj));
        }
    }
}

/// The solved roads' list in the build log (the roads pass).
pub fn print_graph(g: &RoadGraph, proj: &Projection, ground: Ground) {
    let net = RoadNetwork::new(g.clone());
    print(&net, &steep_roads::find(&net, ground), proj);
}

/// The finished package's: printed, and every stretch a finding
/// (`road.steep.REASON`, and `road.surface_step`, which fails the build).
pub fn check(pkg: &WorldPackage, ground: Ground, r: &mut LintReport) {
    let Some(net) = network(pkg) else {
        return;
    };
    let proj = pkg.projection();
    let found = steep_roads::find(&net, ground);
    print(&net, &found, &proj);
    for s in &found {
        let at = point_along(&net.edge(s.edge).points, s.at_m);
        let key = if s.reason == Reason::SurfaceStep {
            "road.surface_step".to_string()
        } else {
            format!("road.steep.{}", s.reason.name())
        };
        r.add_at(
            &key,
            s.to_m - s.from_m,
            Case {
                value: s.grade.abs() * 100.0,
                at,
                osm: net.edge(s.edge).osm_way,
                note: line(&net, s, &proj),
            },
            Place::Edge {
                edge: s.edge as u32,
                from_m: s.from_m,
                to_m: s.to_m,
            },
        );
    }
}

/// The command: the list of a package or a `.ocwroads` as TSV.
pub fn run(pkg: &WorldPackage, ground: Ground, out: &Path) -> std::io::Result<()> {
    let Some(net) = network(pkg) else {
        return Err(std::io::Error::other("no road graph"));
    };
    let proj = pkg.projection();
    let mut found = steep_roads::find(&net, ground);
    print(&net, &found, &proj);
    found.sort_by(|a, b| b.grade.abs().total_cmp(&a.grade.abs()));
    let mut f = std::io::BufWriter::new(std::fs::File::create(out)?);
    writeln!(
        f,
        "reason\tgrade_pct\tprofile_pct\tground_pct\tkind\tclass\tway\tname\tfrom_m\tto_m\tlen_m\tlat\tlon\tedge"
    )?;
    for s in &found {
        let e = net.edge(s.edge);
        let (lat, lon) = proj.unproject(point_along(&e.points, s.at_m));
        writeln!(
            f,
            "{}\t{:.1}\t{:.1}\t{}\t{}\t{:?}\t{}\t{}\t{:.0}\t{:.0}\t{:.0}\t{lat:.6}\t{lon:.6}\t{}",
            s.reason.name(),
            s.grade * 100.0,
            s.profile * 100.0,
            s.ground
                .map_or("-".into(), |g| format!("{:.1}", g * 100.0)),
            if grade_limit(e.class).is_some() {
                "road"
            } else {
                "path"
            },
            e.class,
            e.osm_way,
            e.name.as_deref().unwrap_or("-"),
            s.from_m,
            s.to_m,
            e.length_m(),
            s.edge
        )?;
    }
    f.flush()
}
