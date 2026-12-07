//! The road rules' detectors (spec 4.8.10 part 6, R1 – R10; part 7, I18 –
//! I23 and I14 across UTM-zone borders; W2c (0) "count first"): the
//! package's tiles meshed as both apps draw them, each triangle with its
//! owner (`ocw_render::road_rules::measure_package`). Every place becomes a
//! finding of its class (pending safety classes until W2c's gates, step
//! 7): `world-builder quality` (unless `--no-road-rules`) and `world-builder
//! road-rules --world PKG` (the counts per class and the largest places,
//! CSV).

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ocw_render::road_rules::{RuleFinding, RuleReport, Who, measure_package};
use ocw_world::WorldPackage;
use ocw_world::package::TileKey;
use ocw_worldgen::lint::{Case, LintReport, Place};

/// Measures `pkg` (all tiles, or `tiles`) and prints the counts.
pub fn measure(
    pkg: &WorldPackage,
    tiles: Option<&BTreeSet<TileKey>>,
    across: &[&WorldPackage],
) -> RuleReport {
    let t = Instant::now();
    let r = measure_package(pkg, tiles, across);
    println!("{}", summary(&r, t.elapsed().as_secs_f64()));
    r
}

/// The counts per class (one line each) after a headline.
pub fn summary(r: &RuleReport, secs: f64) -> String {
    let mut s = format!(
        "road rules (R1 – R10, I18 – I23, the drawn meshes): {} places over {:.1} km of strips, {} tiles in {secs:.1} s",
        r.findings.len(),
        r.km,
        r.tiles
    );
    for (key, n, size) in r.counts() {
        let unit = ocw_worldgen::findings::classify(key).map_or("", |c| c.unit);
        s.push_str(&format!("\n  {key}: {n} ({size:.1} {unit})"));
    }
    s
}

/// The OSM way of a finding's piece.
fn osm(pkg: &WorldPackage, who: Who) -> i64 {
    who.edge()
        .and_then(|e| pkg.graph.as_deref().and_then(|g| g.edges.get(e)))
        .map_or(0, |e| e.osm_way)
}

/// The place of a finding: a junction surface's vertex, else a point.
fn place(f: &RuleFinding) -> Place {
    match f.who {
        Who::Patch(v) => Place::Vertex(v),
        _ => match f.other {
            Some(Who::Patch(v)) => Place::Vertex(v),
            _ => Place::Point,
        },
    }
}

/// The note of a finding: its own, the other piece's OSM way, the tile.
fn note(pkg: &WorldPackage, f: &RuleFinding) -> String {
    let other = f.other.map(|o| osm(pkg, o)).filter(|w| *w != 0);
    format!(
        "{}{} (tile {},{})",
        f.note,
        other.map_or(String::new(), |w| format!(", other way {w}")),
        f.tile.x,
        f.tile.z
    )
}

/// Every place as a finding of `r`.
pub fn add_findings(pkg: &WorldPackage, rep: &RuleReport, r: &mut LintReport) {
    for f in &rep.findings {
        r.add_at(
            f.key,
            f64::from(f.value),
            Case {
                value: f64::from(f.value),
                at: [f.at[0], f.at[2]],
                osm: osm(pkg, f.who),
                note: note(pkg, f),
            },
            place(f),
        );
    }
}

/// `world-builder road-rules`: the counts and the largest places per
/// class.
pub fn run(
    world: &Path,
    tiles: Option<&str>,
    across: &[PathBuf],
    csv: Option<&PathBuf>,
    top: usize,
) {
    let pkg = crate::read_package(world);
    let tiles = tiles.map(|t| {
        crate::holes_cmd::parse_tiles(t).unwrap_or_else(|e| {
            eprintln!("--tiles: {e}");
            std::process::exit(2);
        })
    });
    let others: Vec<WorldPackage> = across.iter().map(|p| crate::read_package(p)).collect();
    let others: Vec<&WorldPackage> = others.iter().collect();
    let rep = measure(&pkg, tiles.as_ref(), &others);
    let proj = pkg.projection();
    for key in ocw_render::road_rules::KEYS {
        let mut f: Vec<&RuleFinding> = rep.findings.iter().filter(|f| f.key == key).collect();
        f.sort_by(|a, b| b.value.total_cmp(&a.value));
        for f in f.iter().take(top) {
            let (lat, lon) = proj.unproject([f.at[0], f.at[2]]);
            println!(
                "  {key} {:.2} at ({:.1}, {:.1}) {lat:.5},{lon:.5} way {}: {}",
                f.value,
                f.at[0],
                f.at[2],
                osm(&pkg, f.who),
                note(&pkg, f)
            );
        }
    }
    if let Some(path) = csv {
        let mut out = std::fs::File::create(path).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(2);
        });
        let _ = writeln!(
            out,
            "key,x,y,z,lat,lon,value,samples,tile_x,tile_z,osm_way,who,other,note"
        );
        for f in &rep.findings {
            let (lat, lon) = proj.unproject([f.at[0], f.at[2]]);
            let _ = writeln!(
                out,
                "{},{:.2},{:.2},{:.2},{lat:.6},{lon:.6},{:.3},{},{},{},{},{:?},{:?},\"{}\"",
                f.key,
                f.at[0],
                f.at[1],
                f.at[2],
                f.value,
                f.samples,
                f.tile.x,
                f.tile.z,
                osm(&pkg, f.who),
                f.who,
                f.other,
                note(&pkg, f).replace('"', "'")
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A place of each detector is a pending safety finding with its
    /// class, size and place: reported, not failing a default build.
    #[test]
    fn places_are_pending_findings() {
        let pkg = WorldPackage {
            name: "Test land".into(),
            origin: (47.0, 9.0),
            tile_size_m: 1000.0,
            samples: 2,
            tiles: Default::default(),
            graph: None,
            landuse: None,
            buildings: None,
            bridges: None,
            routes: Vec::new(),
            region: None,
            time_zone: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        };
        let rep = RuleReport {
            tiles: 1,
            km: 1.0,
            findings: vec![
                RuleFinding {
                    key: "road.overlap",
                    at: [10.0, 1.0, -20.0],
                    value: 3.5,
                    samples: 56,
                    tile: TileKey { x: 0, z: -1 },
                    who: Who::Edge(4),
                    other: Some(Who::Edge(7)),
                    note: "Edge(4) on Edge(7)".into(),
                },
                RuleFinding {
                    key: "island.open",
                    at: [12.0, 1.0, -22.0],
                    value: 40.0,
                    samples: 1,
                    tile: TileKey { x: 0, z: -1 },
                    who: Who::Patch(3),
                    other: None,
                    note: "open".into(),
                },
            ],
        };
        let mut r = LintReport {
            keep_all: true,
            ..Default::default()
        };
        add_findings(&pkg, &rep, &mut r);
        assert_eq!(r.found.len(), 2);
        assert_eq!(r.found[0].key, "road.overlap");
        assert_eq!(r.found[0].case.value, 3.5);
        assert_eq!(r.found[0].case.at, [10.0, -20.0]);
        assert_eq!(r.found[1].place, Place::Vertex(3));
        let records = ocw_worldgen::findings::records(&pkg, &r);
        assert_eq!(records[0].class, "road_overlap");
        assert_eq!(records[0].invariant, "I18");
        assert_eq!(records[1].class, "island_open");
        let c = ocw_worldgen::findings::check_report(
            "quality",
            &pkg,
            &r,
            ocw_worldgen::findings::Mode::Fail,
        );
        assert!(c.failure.is_none(), "{c:?}");
        let c = ocw_worldgen::findings::check_report(
            "quality",
            &pkg,
            &r,
            ocw_worldgen::findings::Mode::Strict,
        );
        assert!(c.failure.is_some());
        assert!(summary(&rep, 1.0).contains("road.overlap: 1 (3.5 m²)"));
    }
}
