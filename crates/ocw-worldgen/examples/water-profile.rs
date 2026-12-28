//! Inspect a small extract against a verified Earth tile and optional
//! elevation grids. The tile supplies the coordinate frame. Larger DTMs
//! allow the solver to follow a whole reach across the tile border.

use std::collections::BTreeMap;
use std::path::Path;

use ocw_world::grid::files::read_tile;
use ocw_worldgen::areas::AreaData;
use ocw_worldgen::dem::{Dem, GridTile};
use ocw_worldgen::water::channel::Survey;
use ocw_worldgen::water::network::Network;
use ocw_worldgen::water::{WaterLevels, extract_water};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let usage = "water-profile EXTRACT.osm.pbf TILE.ocwtile [DTM.tif ...]";
    let source = args.next().ok_or(usage)?;
    let (head, pkg) = read_tile(&std::fs::read(args.next().ok_or(usage)?)?)?;
    let (data, controls) = AreaData::read_water_pbf(Path::new(&source))?;
    let mut dem = Dem::from_hgt(Vec::new());
    for path in args {
        dem.add_grid(GridTile::read_geotiff(Path::new(&path), None)?)?;
    }
    dem.finish();
    let projection = pkg.projection();
    let network = Network::from_areas(&data, &controls, &projection);
    let ground = |p: [f64; 2]| {
        if dem.grids.is_empty() {
            pkg.surface_height(p[0], p[1])
        } else {
            let (lat, lon) = projection.unproject(p);
            dem.elevation(lat, lon)
        }
    };
    let bodies = extract_water(&data, &projection);
    let heights: BTreeMap<_, _> = WaterLevels::new(&bodies, 5., &ground)
        .solved(5.)
        .lakes
        .into_iter()
        .collect();
    let mut anchors = BTreeMap::new();
    for basin in &network.basins {
        let level = heights.get(&basin.id).copied().flatten();
        match basin.pond(level, |_, _| false) {
            Ok(pond) => {
                let area = pond.area_m2();
                println!(
                    "Basin {} {:.2} m², {:.2} m level, {} rings, {} triangles",
                    pond.id,
                    area,
                    pond.level,
                    pond.rings.len(),
                    pond.triangles.len()
                );
                for &id in &basin.connections {
                    anchors.insert(id, pond.level);
                }
            }
            Err(reason) => println!("Basin {} keep original ({reason:?})", basin.id),
        }
    }
    let profiles = network.profiles(&Survey {
        ground: &ground,
        // Inspect the longitudinal profile before fitting banks to roads.
        level: &|id| anchors.get(&id).copied(),
        blocked: &|_, _, _| false,
    });
    println!(
        "{} frame, {} reaches fitted, {} retained",
        head.tile.name(),
        profiles.reaches.len(),
        profiles.skipped.len()
    );
    for r in profiles.reaches {
        let first = &r.sections[0];
        let last = r.sections.last().unwrap();
        let name = data.ways[&r.way].tag("name").unwrap_or("");
        let grade = r
            .sections
            .windows(2)
            .map(|w| (w[0].level - w[1].level) / (w[1].distance_m - w[0].distance_m))
            .fold(0., f64::max);
        println!(
            "{} {name} {:?}  {:.1} m, {} sections, {:.2} → {:.2} m, steepest {:.1} %",
            r.way,
            r.ends,
            last.distance_m,
            r.sections.len(),
            first.level,
            last.level,
            grade * 100.
        );
    }
    for (way, ends, reason) in profiles.skipped {
        let name = data.ways[&way].tag("name").unwrap_or("");
        println!("{way} {name} {ends:?}  keep original ({reason:?})");
    }
    Ok(())
}
