//! The reference light of the test places (global illumination, spec 4.6):
//! the maps cut from streamed tiles are read on every platform, and the
//! path tracer finds the table's light in them again. The light grid is
//! tested against the same table.

use std::path::PathBuf;

use ocw_world::light::LightMap;
use ocw_world::light::places::{Place, read};
use ocw_world::light::trace::Tracer;

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/light")
}

fn places() -> Vec<Place> {
    read(&std::fs::read_to_string(folder().join("reference.csv")).unwrap()).unwrap()
}

fn map(p: &Place) -> LightMap {
    let file = folder().join(format!("{}.map", p.map));
    LightMap::unpack(&std::fs::read(file).unwrap()).unwrap()
}

#[test]
fn the_table_has_the_places_the_grid_needs() {
    let places = places();
    assert!(places.len() >= 10, "{}", places.len());
    for p in &places {
        for want in ["east", "west", "up", "down", "south", "north", "road"] {
            assert!(
                p.rows.iter().any(|r| r.surface == want),
                "{} {want}",
                p.name
            );
        }
        for r in &p.rows {
            let v = ocw_world::looks::colour::lum(r.rgb);
            assert!(
                v.is_finite() && v >= 0.0 && r.noise <= 0.02 * r.flat,
                "{r:?}"
            );
        }
    }
    let walls = |p: &Place| p.rows.iter().any(|r| r.surface.starts_with("wall"));
    assert!(places.iter().filter(|p| walls(p)).count() >= 3);
    assert!(
        places
            .iter()
            .any(|p| p.rows.iter().any(|r| r.surface == "ceiling"))
    );
}

/// With far fewer paths than the table's: within the two noises.
#[test]
fn the_path_tracer_finds_the_table_again() {
    for p in places() {
        let m = map(&p);
        let t = Tracer::new(&m, p.light);
        for (i, r) in p.rows.iter().enumerate() {
            assert!(
                !m.inside(r.at + r.normal * 0.02),
                "{} {}",
                p.name,
                r.surface
            );
            let l = t.on(r.at, r.normal, 1024, 40 + i as u64);
            let want = ocw_world::looks::colour::lum(r.rgb);
            let noise = l.noise.hypot(r.noise).max(0.004 * r.flat);
            assert!(
                (l.value() - want).abs() < 5.0 * noise,
                "{} {}: {} instead of {want} (noise {noise})",
                p.name,
                r.surface,
                l.value()
            );
        }
    }
}
