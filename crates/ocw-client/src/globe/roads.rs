//! The roads of every built world on the Change world globe (spec 3.2.1
//! *Start point on the globe*, decision of 2026-12-18): the named roads of
//! the grid's name index (`OCWNAME1`: each named road's chained line,
//! simplified to 8 m, by class) become globe lines for the worlds not
//! ridden now, by zoom – the major roads first as the camera comes down,
//! the streets closer in ([`line_below_km`]); where the graph blocks under
//! the view are read (`ocw_worldstore::globe_blocks`), their roads replace
//! these lines.
//!
//! Pure: the caller draws the lines.

use ocw_world::graph::RoadClass;
use ocw_world::grid::names::NameIndex;

use super::geo::EARTH_RADIUS_KM;

/// Points of index lines at most (the rest is left out, farthest first by
/// the files' order: the files nearest the view come first).
pub const MAX_INDEX_POINTS: usize = 200_000;
/// Pieces longer than this (km) are tested in steps against the read
/// blocks' squares.
const REPLACE_STEP_KM: f64 = 0.5;

/// The altitude (km) below which roads of `class` are drawn from the name
/// index: trunk and primary from 120 km, secondary from 60 km, tertiary
/// from 15 km (where the streets' files are read), the residential and
/// unclassified streets from 10 km, the rest (service roads, tracks,
/// paths) from 6 km. A little before their names (`super::names`).
pub fn line_below_km(class: RoadClass) -> f64 {
    match class {
        RoadClass::Trunk | RoadClass::Primary => 120.0,
        RoadClass::Secondary => 60.0,
        RoadClass::Tertiary => 15.0,
        RoadClass::Unclassified | RoadClass::Residential => 10.0,
        _ => 6.0,
    }
}

/// Roughly the distance (km) from `at` to the piece `a`–`b` (the line's
/// cull; a flat plane around `at`, exact enough within a few hundred km).
fn near_km(at: (f64, f64), a: [f64; 2], b: [f64; 2]) -> f64 {
    let k = EARTH_RADIUS_KM.to_radians();
    let c = at.0.to_radians().cos();
    let xy = |p: [f64; 2]| [(p[1] - at.1) * k * c, (p[0] - at.0) * k];
    let (a, b) = (xy(a), xy(b));
    let d = [b[0] - a[0], b[1] - a[1]];
    let len2 = d[0] * d[0] + d[1] * d[1];
    let t = if len2 > 0.0 {
        (-(a[0] * d[0] + a[1] * d[1]) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a[0] + d[0] * t).hypot(a[1] + d[1] * t)
}

/// The index's roads as globe lines – (lat, lon, height m) points, the
/// height NaN (the drawing lays them on the relief) – for the camera at
/// `altitude_km` over `at`: the classes drawn from that altitude, roads
/// with a piece within `reach_km` of `at`; the pieces whose middle
/// `replaced` names (a read block's square) are left out.
pub fn index_lines(
    files: &[&NameIndex],
    at: (f64, f64),
    reach_km: f64,
    altitude_km: f64,
    replaced: &dyn Fn(f64, f64) -> bool,
) -> Vec<Vec<[f64; 3]>> {
    let mut out: Vec<Vec<[f64; 3]>> = Vec::new();
    let mut points = 0usize;
    for f in files {
        for r in &f.roads {
            if altitude_km > line_below_km(r.class) || r.points.len() < 2 {
                continue;
            }
            if !r
                .points
                .windows(2)
                .any(|w| near_km(at, w[0], w[1]) <= reach_km)
            {
                continue;
            }
            let mut run: Vec<[f64; 3]> = Vec::new();
            for w in r.points.windows(2) {
                // Long pieces in steps, so a read block takes only its part.
                let steps = (near_km((w[0][0], w[0][1]), w[0], w[1]) / REPLACE_STEP_KM)
                    .ceil()
                    .clamp(1.0, 400.0) as usize;
                let at_t = |t: f64| {
                    [
                        w[0][0] + (w[1][0] - w[0][0]) * t,
                        w[0][1] + (w[1][1] - w[0][1]) * t,
                    ]
                };
                let gone: Vec<bool> = (0..steps)
                    .map(|i| {
                        let (p, q) = (
                            at_t(i as f64 / steps as f64),
                            at_t((i + 1) as f64 / steps as f64),
                        );
                        replaced((p[0] + q[0]) * 0.5, (p[1] + q[1]) * 0.5)
                    })
                    .collect();
                for (i, &g) in gone.iter().enumerate() {
                    if g {
                        if run.len() >= 2 {
                            points += run.len();
                            out.push(std::mem::take(&mut run));
                        }
                        run.clear();
                        continue;
                    }
                    // Only where the line starts, ends or meets a block.
                    if run.is_empty() {
                        let p = at_t(i as f64 / steps as f64);
                        run.push([p[0], p[1], f64::NAN]);
                    }
                    if i + 1 == steps || gone[i + 1] {
                        let q = at_t((i + 1) as f64 / steps as f64);
                        run.push([q[0], q[1], f64::NAN]);
                    }
                }
            }
            if run.len() >= 2 {
                points += run.len();
                out.push(run);
            }
            if points >= MAX_INDEX_POINTS {
                return out;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::geo::UtmZone;
    use ocw_world::grid::names::{NameLevel, NamedRoad};
    use ocw_world::grid::root::Square;

    fn file(roads: Vec<NamedRoad>) -> NameIndex {
        NameIndex {
            square: Square {
                zone: UtmZone::parse("32N").unwrap(),
                e_km: 448,
                n_km: 5376,
            },
            level: NameLevel::Places,
            places: Vec::new(),
            roads,
        }
    }

    fn road(class: RoadClass, name: &str, lat: f64) -> NamedRoad {
        NamedRoad {
            class,
            name: name.into(),
            points: (0..5).map(|i| [lat, 8.40 + 0.01 * i as f64]).collect(),
        }
    }

    /// The index's roads become lines by zoom: the major roads from high
    /// up, the streets only close in; far roads are culled; the pieces in
    /// a read block's square are left out.
    #[test]
    fn index_roads_become_globe_lines_by_zoom() {
        let f = file(vec![
            road(RoadClass::Primary, "Bundesstrasse", 48.90),
            road(RoadClass::Secondary, "Landstrasse", 48.91),
            road(RoadClass::Residential, "Talweg", 48.92),
            road(RoadClass::Primary, "Fernstrasse", 50.50),
        ]);
        let at = (48.91, 8.42);
        let none = |_: f64, _: f64| false;
        let lines = |alt: f64| index_lines(&[&f], at, 50.0, alt, &none);
        assert!(lines(200.0).is_empty(), "nothing from 200 km");
        assert_eq!(lines(100.0).len(), 1, "the primary road from 120 km");
        assert_eq!(lines(40.0).len(), 2, "and the secondary from 60 km");
        let close = lines(8.0);
        assert_eq!(
            close.len(),
            3,
            "and the street close in; the far road culled"
        );
        assert!(close.iter().all(|l| l.len() == 5 && l[0][2].is_nan()));
        assert!((close[0][0][0] - 48.90).abs() < 1e-9);
        // A read block over the middle of the roads: each is cut in two.
        let block = |_: f64, lon: f64| (8.412..8.428).contains(&lon);
        let cut = index_lines(&[&f], at, 50.0, 8.0, &block);
        assert_eq!(cut.len(), 6, "{cut:?}");
        assert!(cut.iter().all(|l| l.len() == 2));
        assert!(index_lines(&[&f], at, 50.0, 8.0, &|_, _| true).is_empty());
    }
}
