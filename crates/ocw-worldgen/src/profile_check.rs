//! The road profiles' own check (spec 4.3 *Grade limits*, 4.8.10 B3): what
//! a rider meets on the stored heights of every road with a grade limit
//! (paths and tracks follow their terrain and are left out) – intervals
//! steeper than the class grade + 1 %, samples where the grade changes
//! faster than the class allows, and humps a wheel feels (the height more
//! than [`HUMP_M`] off the line between [`HUMP_HALF_M`] before and behind,
//! as `examples/height-probe` measures the drawn road). Printed after the
//! height solve in the build log and by `world-builder check`.

use ocw_world::graph::{Edge, PROFILE_STEP_M, RoadGraph};

use crate::profile::{change_limit, grade_limit};
use crate::surface_solve::GRADE_ALLOWANCE;

/// A hump: the height off the line between the points this far before
/// and behind (m) …
pub const HUMP_HALF_M: f64 = 1.5;
/// … by more than this (m).
pub const HUMP_M: f64 = 0.04;
/// The grade's tolerance over its limit for the count (the heights are
/// rounded to 1 mm: 1 mm over a 1 m interval is 0.1 %).
const GRADE_TOL: f64 = 0.005;
/// A change of grade beyond the class's limit by more than this counts.
const CHANGE_TOL: f64 = 0.01;
/// Intervals shorter than this carry no grade or change of grade of their
/// own (m; the solve's rows likewise).
const MIN_INTERVAL_M: f64 = 1.0;

/// One finding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Finding {
    pub edge: usize,
    pub at_m: f64,
    /// The grade (too steep), the change of grade (kink) or the height off
    /// the line (hump, m).
    pub value: f64,
}

/// What the check found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProfileCheck {
    pub roads_km: f64,
    /// Intervals steeper than the class grade + 1 %.
    pub too_steep: Vec<Finding>,
    /// Samples whose change of grade exceeds the class's limit.
    pub kinks: Vec<Finding>,
    /// Humps (one per sample, the largest of its neighbourhood).
    pub humps: Vec<Finding>,
}

fn arcs(e: &Edge) -> Vec<f64> {
    let n = e.profile.len();
    let len = e.length_m();
    (0..n)
        .map(|i| {
            if i + 1 == n && n > 1 {
                len
            } else {
                (i as f64 * PROFILE_STEP_M).min(len)
            }
        })
        .collect()
}

fn height(a: &[f64], p: &[f64], s: f64) -> f64 {
    let k = a.partition_point(|&x| x <= s).clamp(1, a.len() - 1);
    let (a0, a1) = (a[k - 1], a[k]);
    let t = if a1 - a0 > 1e-9 {
        ((s - a0) / (a1 - a0)).clamp(0.0, 1.0)
    } else {
        1.0
    };
    p[k - 1] + (p[k] - p[k - 1]) * t
}

/// The check of every road of `g` with a grade limit, bridges and tunnels
/// included.
pub fn check(g: &RoadGraph) -> ProfileCheck {
    let mut out = ProfileCheck::default();
    for (ei, e) in g.edges.iter().enumerate() {
        let Some(limit) = grade_limit(e.class) else {
            continue;
        };
        let n = e.profile.len();
        if n < 2 || e.from == e.to {
            continue;
        }
        out.roads_km += e.length_m() / 1000.0;
        let a = arcs(e);
        let p = &e.profile;
        let grade = |i: usize| (p[i + 1] - p[i]) / (a[i + 1] - a[i]).max(1e-9);
        for i in 0..n - 1 {
            if a[i + 1] - a[i] >= MIN_INTERVAL_M
                && grade(i).abs() > limit + GRADE_ALLOWANCE + GRADE_TOL
            {
                out.too_steep.push(Finding {
                    edge: ei,
                    at_m: a[i],
                    value: grade(i),
                });
            }
        }
        for i in 1..n - 1 {
            let (d0, d1) = (a[i] - a[i - 1], a[i + 1] - a[i]);
            if d0 < MIN_INTERVAL_M || d1 < MIN_INTERVAL_M {
                continue;
            }
            let change = grade(i) - grade(i - 1);
            if change.abs() > change_limit(e.class) * 0.5 * (d0 + d1) + CHANGE_TOL {
                out.kinks.push(Finding {
                    edge: ei,
                    at_m: a[i],
                    value: change,
                });
            }
        }
        // Humps: the deviation is piecewise linear in s, its extremes at
        // the samples and HUMP_HALF_M before and behind them.
        let len = a[n - 1];
        for i in 0..n {
            let mut worst = 0.0f64;
            for s in [a[i] - HUMP_HALF_M, a[i], a[i] + HUMP_HALF_M] {
                if s < HUMP_HALF_M || s > len - HUMP_HALF_M {
                    continue;
                }
                let off = height(&a, p, s)
                    - 0.5 * (height(&a, p, s - HUMP_HALF_M) + height(&a, p, s + HUMP_HALF_M));
                if off.abs() > worst.abs() {
                    worst = off;
                }
            }
            if worst.abs() > HUMP_M {
                out.humps.push(Finding {
                    edge: ei,
                    at_m: a[i],
                    value: worst,
                });
            }
        }
    }
    let by_size = |v: &mut Vec<Finding>| {
        v.sort_by(|x, y| {
            y.value
                .abs()
                .total_cmp(&x.value.abs())
                .then(x.edge.cmp(&y.edge))
                .then(x.at_m.total_cmp(&y.at_m))
        })
    };
    by_size(&mut out.too_steep);
    by_size(&mut out.kinks);
    by_size(&mut out.humps);
    out
}

impl ProfileCheck {
    /// One line for the build log.
    pub fn summary(&self) -> String {
        let worst = |v: &[Finding], scale: f64, unit: &str| {
            v.first().map_or(String::new(), |f| {
                format!(" (worst {:.1}{unit})", f.value.abs() * scale)
            })
        };
        format!(
            "road profiles ({:.0} km of roads with a grade limit): {} intervals steeper than the class grade + 1 %{}, {} samples changing grade faster than the class allows{}, {} humps over {:.0} cm on {:.0} m{}",
            self.roads_km,
            self.too_steep.len(),
            worst(&self.too_steep, 100.0, " %"),
            self.kinks.len(),
            worst(&self.kinks, 100.0, " points"),
            self.humps.len(),
            HUMP_M * 100.0,
            2.0 * HUMP_HALF_M,
            worst(&self.humps, 100.0, " cm"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::graph::RoadClass;
    use ocw_world::junction::fixtures::{Road, graph};

    fn one(len: f64, h: impl Fn(f64) -> f64 + 'static) -> RoadGraph {
        let v = [[0.0, 0.0], [len, 0.0]];
        graph(
            &v,
            vec![Road::straight(&v, 0, 1, RoadClass::Residential, 5.0, h)],
        )
    }

    #[test]
    fn an_even_climb_is_clean() {
        let c = check(&one(100.0, |s| 0.12 * s));
        assert!(
            c.too_steep.is_empty() && c.kinks.is_empty() && c.humps.is_empty(),
            "{c:?}"
        );
        assert!((c.roads_km - 0.1).abs() < 1e-9);
    }

    /// The Calle Valois profile before the fix: 5.2 m over the last 15 m.
    #[test]
    fn a_hump_before_the_junction_is_found() {
        let c = check(&one(40.9, |s| {
            if s < 25.0 {
                21.0 + 0.06 * s
            } else {
                22.5 + 5.0 * ((s - 25.0) / 15.0).min(1.0)
            }
        }));
        assert!(!c.too_steep.is_empty(), "{}", c.summary());
        assert!(!c.kinks.is_empty(), "{}", c.summary());
        assert!(!c.humps.is_empty(), "{}", c.summary());
        assert!(c.too_steep[0].value > 0.3, "{:?}", c.too_steep[0]);
    }

    #[test]
    fn paths_follow_their_terrain_and_are_left_out() {
        let v = [[0.0, 0.0], [50.0, 0.0]];
        let g = graph(
            &v,
            vec![Road::straight(&v, 0, 1, RoadClass::Path, 2.0, |s| {
                if s < 25.0 { 0.0 } else { 0.6 * (s - 25.0) }
            })],
        );
        assert_eq!(check(&g), ProfileCheck::default());
    }
}
