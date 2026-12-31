//! `world-builder steep-roads` and the build's own list: every rideable way
//! steeper than 30 % as it is ridden, with a clue to its cause (spec 4.3 *Steep
//! roads are listed with their reason*, [`ocw_worldgen::steep_roads`]).

use std::io::Write as _;
use std::path::Path;

use ocw_world::geo::Projection;
use ocw_world::{RoadNetwork, WorldPackage};
use ocw_worldgen::lint::{Case, LintReport, Place};
use ocw_worldgen::profile::grade_limit;
use ocw_worldgen::steep_roads::{self, Ground, Reason, Steep};
use ocw_worldgen::surface_solve::point_along;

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
        e.name.as_deref().map_or(String::new(), |n| format!(
            " {}",
            n.replace(char::is_control, " ")
        )),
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
            .filter(|s| r == Reason::SurfaceStep || grade_limit(net.edge(s.edge).class).is_some())
            .collect();
        v.sort_by(|a, b| b.grade.abs().total_cmp(&a.grade.abs()));
        for s in v.into_iter().take(5) {
            println!("  steep {}", line(net, s, proj));
        }
    }
}

/// Every steep stretch goes in the findings. The source terrain is
/// independent of the built map and is available only in the stand-alone
/// command. A structural explanation is still useful without the DEM.
pub fn check(pkg: &WorldPackage, r: &mut LintReport) {
    let Some(net) = network(pkg) else { return };
    let proj = pkg.projection();
    let found = steep_roads::find(&net, None);
    print(&net, &found, &proj);
    for s in &found {
        let at = point_along(&net.edge(s.edge).points, s.at_m);
        let key = format!("road.steep.{}", s.reason.name());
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

/// Map names are free text. Keep a single TSV field and prevent a
/// spreadsheet from interpreting a name as a formula when opening it.
fn tsv_name(name: Option<&str>) -> String {
    let Some(name) = name else { return "-".into() };
    let mut field = name.replace(char::is_control, " ");
    if field.trim_start().starts_with(['=', '+', '-', '@', '"']) {
        field.insert(0, '\'');
    }
    field
}

/// The command: the list of a package or a `.ocwroads` as TSV.
pub fn run(pkg: &WorldPackage, ground: Ground<'_>, out: &Path) -> std::io::Result<()> {
    let Some(net) = network(pkg) else {
        return Err(std::io::Error::other("no road graph"));
    };
    let proj = pkg.projection();
    let mut found = steep_roads::find(&net, ground);
    print(&net, &found, &proj);
    found.sort_by(|a, b| b.grade.abs().total_cmp(&a.grade.abs()));
    write_report(&net, &proj, &found, out)
}

fn write_report(
    net: &RoadNetwork,
    proj: &Projection,
    found: &[Steep],
    out: &Path,
) -> std::io::Result<()> {
    // The target may be another input, including a hard link to the world.
    let mut f = std::io::BufWriter::new(std::fs::File::create_new(out)?);
    writeln!(
        f,
        "reason\tgrade_pct\tprofile_pct\tground_pct\tkind\tclass\tway\tname\tfrom_m\tto_m\tlen_m\tlat\tlon\tedge"
    )?;
    for s in found {
        let e = net.edge(s.edge);
        let (lat, lon) = proj.unproject(point_along(&e.points, s.at_m));
        writeln!(
            f,
            "{}\t{:.4}\t{:.4}\t{}\t{}\t{:?}\t{}\t{}\t{:.2}\t{:.2}\t{:.2}\t{lat:.6}\t{lon:.6}\t{}",
            s.reason.name(),
            s.grade * 100.0,
            s.profile * 100.0,
            s.ground.map_or("-".into(), |g| format!("{:.4}", g * 100.0)),
            if grade_limit(e.class).is_some() {
                "road"
            } else {
                "path"
            },
            e.class,
            e.osm_way,
            tsv_name(e.name.as_deref()),
            s.from_m,
            s.to_m,
            e.length_m(),
            s.edge
        )?;
    }
    f.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_never_replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("slopes.tsv");
        let g = ocw_world::junction::fixtures::t_junction(
            ocw_world::graph::RoadClass::Secondary,
            0.,
            0.,
        );
        let net = RoadNetwork::new(g);
        let write = || write_report(&net, &Projection::local(28., -16.), &[], &path);
        write().unwrap();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .starts_with("reason\tgrade_pct")
        );
        std::fs::write(&path, "other data").unwrap();
        assert_eq!(
            write().unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), "other data");
    }

    #[test]
    fn a_street_name_stays_one_text_field() {
        assert_eq!(tsv_name(None), "-");
        assert_eq!(tsv_name(Some("L'Église\tA\r\nB")), "L'Église A  B");
        assert_eq!(tsv_name(Some(" \t=1+1")), "'  =1+1");
        assert_eq!(tsv_name(Some("\"street\"")), "'\"street\"");
        assert_eq!(tsv_name(Some("Calle Valois")), "Calle Valois");
    }
}
