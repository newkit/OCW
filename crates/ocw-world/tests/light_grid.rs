//! The light grid (global illumination, spec 4.6.6) against the reference
//! light of the test places: started there, and ridden there from 300 m
//! away while the 1 m blocks come and go.

use std::path::PathBuf;

use glam::Vec3;
use ocw_world::light::map::Reach;
use ocw_world::light::places::{Place, Row, read};
use ocw_world::light::trace::SIX_NAMES;
use ocw_world::light::{GridSpec, LightGrid, LightMap};
use ocw_world::looks::colour::lum;

/// The desktop's finest two levels, narrower: the light within 20 m of the
/// rider is the same, in a fraction of the time.
const WIDE: GridSpec = GridSpec {
    cells: &[2.0, 8.0],
    probes: [30, 12, 30],
    below: 4,
    ..GridSpec::DESKTOP
};
/// The same within 10 m.
const SMALL: GridSpec = GridSpec {
    probes: [20, 12, 20],
    ..WIDE
};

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

/// How far the grid may be off on a surface: 10 % where the light is above
/// 0.3 of today's flat light, 3 % of today's below that. Two surfaces get
/// more, their light changes within less than a probe's distance: what the
/// sun flecks right under the rider send up in the forest, and the ceiling
/// of a bridge 5 m over a road that is bright only at its edges.
fn limit(p: &Place, r: &Row) -> f32 {
    let want = lum(r.rgb);
    match (p.name.as_str(), r.surface.as_str()) {
        ("forest-summer", "down") => 0.08 * r.flat,
        ("bridge", "ceiling") => 0.06 * r.flat,
        _ if want > 0.3 * r.flat => 0.1 * want,
        _ => 0.03 * r.flat,
    }
}

/// What the grid shows on the table's surfaces within `reach` metres
/// against the table.
fn wrong(p: &Place, g: &LightGrid, reach: f32) -> Vec<String> {
    p.rows
        .iter()
        .filter(|r| r.at.distance(p.rows[0].at) < reach)
        .filter_map(|r| {
            let free = SIX_NAMES.contains(&r.surface.as_str());
            let s = g.shade(r.at, r.normal, if free { 0.0 } else { g.spec().lift });
            let (got, want, limit) = (lum(s.rgb), lum(r.rgb), limit(p, r));
            ((got - want).abs() > limit).then(|| {
                format!(
                    "{} {}: {got:.1} instead of {want:.1} (+- {limit:.1})",
                    p.name, r.surface
                )
            })
        })
        .collect()
}

/// Runs `f` for every place, each on its own thread; all it finds wrong.
fn everywhere(f: impl Fn(&Place, &LightMap) -> Vec<String> + Sync) {
    let places = places();
    let found: Vec<String> = std::thread::scope(|s| {
        let work: Vec<_> = places.iter().map(|p| s.spawn(|| f(p, &map(p)))).collect();
        work.into_iter().flat_map(|w| w.join().unwrap()).collect()
    });
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn the_grid_finds_the_reference_light() {
    everywhere(|p, m| {
        let mut g = LightGrid::new(if p.name == "square" { WIDE } else { SMALL });
        while g.work(m, &p.light, p.rows[0].at, 4096).probes > 0 {}
        g.blend(&p.light, 0.1, usize::MAX);
        wrong(p, &g, 20.0)
    });
}

#[test]
fn it_finds_it_after_a_ride_too() {
    everywhere(|p, all| {
        let end = p.rows[0].at;
        let mut m = LightMap::new(all.origin, all.tile_m, Reach::BROWSER);
        let mut g = LightGrid::new(SMALL);
        // 300 m at 10 m/s, ten steps a second, along the ground (the
        // place's own height at the end), with fewer probes than would be
        // needed to keep up with all of them.
        for i in 0..=300 {
            let left = (300 - i) as f32;
            let (x, z) = (end.x - left * 0.8, end.z - left * 0.6);
            let y = match all.ground(x, z) {
                Some(y) if left > 60.0 => y + 1.2,
                _ => end.y,
            };
            let at = Vec3::new(x, y, z);
            m.follow(at);
            // The blocks come late, and once they are gone for a while.
            if i % 40 == 20 {
                m.fill(all);
            }
            if i == 260 {
                m = LightMap::new(all.origin, all.tile_m, Reach::BROWSER);
                m.follow(at);
            }
            g.work(&m, &p.light, at, 200);
            g.blend(&p.light, 0.1, usize::MAX);
        }
        m.fill(all);
        for _ in 0..200 {
            g.work(&m, &p.light, end, 1024);
            g.blend(&p.light, 0.1, usize::MAX);
        }
        wrong(p, &g, 10.0)
    });
}
