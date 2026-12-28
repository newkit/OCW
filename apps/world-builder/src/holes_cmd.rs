//! The build's own measure of holes in the road surface (spec 4.8.10 W2b
//! (6), I14): the package's tiles meshed as both apps draw them – the
//! renderer's own `tile_road_meshes` with the stored junction surfaces – and
//! probed from above (`ocw_render::road_holes::measure_package`). Every
//! place of holes above `TOLERANCE_M2` becomes a `road.holes` finding (its
//! area in m², its place, its road's OSM way), which fails the build like
//! any safety class: `package` (its last check), the `junctions` post-step,
//! `world-builder quality`. `world-builder holes --world PKG` prints the
//! places and writes them as CSV. A tile whose road meshes have triangles
//! of mixed vertex codes (cut open by the shader's dead-end fade, bug
//! 2026-12-18) is a `road.holes` finding as well.
//!
//! Since the smaller of two ways ends at the bigger one's edge (R3, v-next)
//! ground may go missing there as well as lie double: the holes that cut
//! opened are told apart, and `holes --opened` fails for them alone. PKG may
//! be a zone of a cut grid (`…/grid.json#32N`): `scripts/two-pass/step.sh`
//! checks what riders stream this way.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ocw_render::road_holes::{HolePlace, PackageHoles, TOLERANCE_M2, measure_package};
use ocw_world::WorldPackage;
use ocw_world::package::TileKey;
use ocw_worldgen::lint::{Case, LintReport, Place};

/// The lint key of a place of holes (class `road_hole`, I14).
pub const KEY: &str = "road.holes";

/// Measures `pkg` (all tiles, or `tiles`) and prints one line.
pub fn measure(pkg: &WorldPackage, tiles: Option<&BTreeSet<TileKey>>) -> PackageHoles {
    let t = Instant::now();
    let h = measure_package(pkg, tiles);
    println!("{}", summary(&h, t.elapsed().as_secs_f64()));
    h
}

/// The measure's line for the build log.
pub fn summary(h: &PackageHoles, secs: f64) -> String {
    let found: Vec<&HolePlace> = h.findings().collect();
    let big: f32 = found.iter().map(|p| p.area_m2).sum();
    format!(
        "road holes (I14, the drawn meshes): {} places above {TOLERANCE_M2} m² ({big:.1} m²), {:.1} m² in all over {:.1} km of strips ({:.3} m²/km), opened by the cut to one surface {} ({:.1} m²), {} step samples, {:.1} m² culled carriageway, {} triangles of mixed vertex codes in {} tiles; {} tiles in {secs:.1} s",
        found.len(),
        h.area_m2(),
        h.km,
        f64::from(h.area_m2()) / h.km.max(1e-9),
        h.opened_findings().count(),
        h.opened_findings().map(|p| p.area_m2).sum::<f32>(),
        h.steps(),
        h.inverted_m2,
        h.mixed.iter().map(|m| m.1).sum::<usize>(),
        h.mixed.len(),
        h.tiles,
    )
}

/// One place's note in the findings.
fn note(p: &HolePlace) -> String {
    format!(
        "{} samples {:?} at {:?} on a {:?} {:.1} m wide (tile {},{})",
        p.samples, p.probe, p.place, p.class, p.width_m, p.tile.x, p.tile.z
    )
}

/// The places above the tolerance as `road.holes` findings of `r`.
pub fn add_findings(pkg: &WorldPackage, h: &PackageHoles, r: &mut LintReport) {
    let g = pkg.graph.as_deref();
    for p in h.findings() {
        let osm = p
            .edge
            .and_then(|e| g.and_then(|g| g.edges.get(e)))
            .map_or(0, |e| e.osm_way);
        // A point: the quality level marks the nearest road round it.
        r.add_at(
            KEY,
            f64::from(p.area_m2),
            Case {
                value: f64::from(p.area_m2),
                at: [p.at[0], p.at[2]],
                osm,
                note: note(p),
            },
            Place::Point,
        );
    }
    // Triangles of mixed vertex codes: the fade cuts them open (any is a
    // fault of the road meshes, not of the world's data).
    for (k, n, area, at) in &h.mixed {
        r.add_at(
            KEY,
            f64::from(*area),
            Case {
                value: f64::from(*area),
                at: [f64::from(at[0]), f64::from(at[2])],
                osm: 0,
                note: format!(
                    "{n} triangles of mixed vertex codes (tile {},{}): the dead-end fade cuts them open",
                    k.x, k.z
                ),
            },
            Place::Point,
        );
    }
}

/// Measures `pkg` and adds its findings to `r` (the build's checks).
pub fn check(pkg: &WorldPackage, r: &mut LintReport) {
    let h = measure(pkg, None);
    add_findings(pkg, &h, r);
}

/// Parses `x,z;x,z…` tile keys.
pub fn parse_tiles(s: &str) -> Result<BTreeSet<TileKey>, String> {
    s.split(';')
        .filter(|t| !t.trim().is_empty())
        .map(|t| {
            let (x, z) = t.split_once(',').ok_or(format!("{t}: x,z"))?;
            Ok(TileKey {
                x: x.trim().parse().map_err(|e| format!("{t}: {e}"))?,
                z: z.trim().parse().map_err(|e| format!("{t}: {e}"))?,
            })
        })
        .collect()
}

/// `world-builder holes`: the places of a package, the largest first.
/// `opened`: fails only where the cut to one surface opened one.
pub fn run(world: &Path, tiles: Option<&str>, csv: Option<&PathBuf>, top: usize, opened: bool) {
    let pkg = crate::lod_cmd::read_world(world).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    let tiles = tiles.map(|t| {
        parse_tiles(t).unwrap_or_else(|e| {
            eprintln!("--tiles: {e}");
            std::process::exit(2);
        })
    });
    let h = measure(&pkg, tiles.as_ref());
    let proj = pkg.projection();
    let shown = if opened { &h.opened } else { &h.places };
    for p in shown.iter().take(top) {
        let (lat, lon) = proj.unproject([p.at[0], p.at[2]]);
        println!(
            "  {:.2} m² at ({:.1}, {:.1}) {lat:.5},{lon:.5}: {}",
            p.area_m2,
            p.at[0],
            p.at[2],
            note(p)
        );
    }
    if let Some(path) = csv {
        let mut f = std::fs::File::create(path).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(2);
        });
        let _ = writeln!(
            f,
            "x,y,z,lat,lon,area_m2,samples,probe,place,class,width_m,tile_x,tile_z"
        );
        for p in &h.places {
            let (lat, lon) = proj.unproject([p.at[0], p.at[2]]);
            let _ = writeln!(
                f,
                "{:.2},{:.2},{:.2},{lat:.6},{lon:.6},{:.4},{},{:?},{:?},{:?},{:.1},{},{}",
                p.at[0],
                p.at[1],
                p.at[2],
                p.area_m2,
                p.samples,
                p.probe,
                p.place,
                p.class,
                p.width_m,
                p.tile.x,
                p.tile.z
            );
        }
    }
    for (k, n, area, at) in &h.mixed {
        println!(
            "  {n} triangles of mixed vertex codes ({area:.2} m²) in tile {},{}, the first at ({:.1}, {:.1})",
            k.x, k.z, at[0], at[2]
        );
    }
    if opened {
        let n = h.opened_findings().count();
        if n > 0 {
            eprintln!("{n} places with no road where two ways were made one (4.8.10 R3, I14)");
            std::process::exit(1);
        }
        return;
    }
    let n = h.findings().count() + h.mixed.len();
    if n > 0 && crate::quality_cmd::mode() != ocw_worldgen::findings::Mode::Report {
        eprintln!("{n} places of holes in the road surface (I14)");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_render::road_holes::{Place as Where, Probe};
    use ocw_world::graph::RoadClass;

    fn place(area: f32) -> HolePlace {
        HolePlace {
            at: [12.0, 3.0, -40.0],
            area_m2: area,
            samples: (area / 0.0625) as usize,
            probe: Probe::Gap,
            place: Where::Joint(3),
            tile: TileKey { x: 0, z: -1 },
            class: RoadClass::Residential,
            width_m: 5.0,
            edge: None,
            first: 0,
        }
    }

    /// A place above the tolerance is a `road.holes` finding with its area
    /// and place and fails the build (I14); one at the tolerance is not.
    #[test]
    fn places_of_holes_are_failing_findings() {
        let h = PackageHoles {
            places: vec![place(4.0), place(TOLERANCE_M2)],
            ..Default::default()
        };
        let mut r = LintReport {
            keep_all: true,
            ..Default::default()
        };
        let empty = test_package();
        add_findings(&empty, &h, &mut r);
        assert_eq!(r.found.len(), 1);
        let f = &r.found[0];
        assert_eq!(f.key, KEY);
        assert_eq!(f.case.value, 4.0);
        assert_eq!(f.case.at, [12.0, -40.0]);
        let class = ocw_worldgen::findings::classify(KEY).unwrap();
        assert_eq!(class.invariant, "I14");
        let c = ocw_worldgen::findings::check_report(
            "package",
            &empty,
            &r,
            ocw_worldgen::findings::Mode::Fail,
        );
        assert!(c.failure.is_some(), "{c:?}");
        let records = ocw_worldgen::findings::records(&empty, &r);
        assert_eq!(records[0].class, "road_hole");
        assert_eq!(records[0].size, 4.0);
    }

    /// A tile with triangles of mixed vertex codes (the dead-end fade cuts
    /// them open, bug 2026-12-18) is a failing `road.holes` finding.
    #[test]
    fn mixed_vertex_codes_are_failing_findings() {
        let h = PackageHoles {
            mixed: vec![(TileKey { x: 2, z: -3 }, 5, 1.5, [10.0, 4.0, -20.0])],
            ..Default::default()
        };
        let mut r = LintReport {
            keep_all: true,
            ..Default::default()
        };
        let empty = test_package();
        add_findings(&empty, &h, &mut r);
        assert_eq!(r.found.len(), 1);
        assert_eq!(r.found[0].key, KEY);
        assert_eq!(r.found[0].case.at, [10.0, -20.0]);
        assert!(r.found[0].case.note.contains("mixed vertex codes"));
        let c = ocw_worldgen::findings::check_report(
            "package",
            &empty,
            &r,
            ocw_worldgen::findings::Mode::Fail,
        );
        assert!(c.failure.is_some(), "{c:?}");
        assert!(summary(&h, 1.0).contains("5 triangles of mixed vertex codes in 1 tiles"));
    }

    #[test]
    fn tiles_parse() {
        let t = parse_tiles("-11,11; 0,2").unwrap();
        assert!(t.contains(&TileKey { x: -11, z: 11 }));
        assert!(t.contains(&TileKey { x: 0, z: 2 }));
        assert!(parse_tiles("3").is_err());
    }

    fn test_package() -> WorldPackage {
        WorldPackage {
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
        }
    }
}
