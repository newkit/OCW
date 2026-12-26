//! The world check of buildings on slopes (spec 4.8.11 (d)): every window
//! and door of the houses as both apps draw them (`ocw_render::house_site`:
//! the ground floor at the entrance side, the base below, the window guard)
//! against the drawn ground. An opening more than 0.1 m under the ground
//! counts as `building.window_buried` / `building.door_buried` (safety,
//! I15: either fails the build, like `plants-check` refuses a plant on a
//! road), shown in the build dashboard's World quality panel. `world-builder buildings-check --world PKG` prints the
//! counts, also for the earlier drawings (`--legacy`).
//!
//! The base is per side (decision 2026-12-25): a plain base taller than one
//! storey and the plinth above the drawn ground on any wall counts as
//! `building.base_over_storey`, and fails the build too.

use std::path::Path;
use std::time::Instant;

use ocw_render::house_check::{HouseDrawing, measure_package, tile_triangles, with_tile_houses};
use ocw_render::house_site::{
    BuriedCount, OpeningKind, base_pieces, base_top_over_ground, wall_plans,
};
use ocw_world::WorldPackage;
use ocw_worldgen::lint::{Case, LintReport, Place};

/// The lint keys.
pub const WINDOW_KEY: &str = "building.window_buried";
pub const DOOR_KEY: &str = "building.door_buried";
pub const BASE_KEY: &str = "building.base_over_storey";

/// The measure's line for the build log.
pub fn summary(c: &BuriedCount, what: &str, secs: f64) -> String {
    format!(
        "buildings on slopes (4.8.11 (d), {what}): {} buildings, {} windows, {} doors; buried: {} windows, {} doors; storeys below the ground floor on {} buildings; bases over a storey and the plinth: {} walls of {} buildings, tallest base {:.1} m; in {secs:.1} s",
        c.buildings,
        c.windows,
        c.doors,
        c.window_buried,
        c.door_buried,
        c.lowered,
        c.base_over,
        c.base_over_buildings,
        c.base_max,
    )
}

/// Measures `pkg` drawn as `drawing` and prints one line.
pub fn measure(pkg: &WorldPackage, drawing: HouseDrawing) -> BuriedCount {
    let t = Instant::now();
    let c = measure_package(pkg, None, drawing);
    let what = match drawing {
        HouseDrawing::PerSide => "as drawn",
        HouseDrawing::OneBase => "drawn with one base up to the ground floor",
        HouseDrawing::Before => "drawn as before 4.8.11",
    };
    println!("{}", summary(&c, what, t.elapsed().as_secs_f64()));
    c
}

/// The buried openings and the too tall bases as findings of `r`.
pub fn add_findings(c: &BuriedCount, r: &mut LintReport) {
    for (at, under, kind) in &c.places {
        let key = match kind {
            OpeningKind::Window | OpeningKind::BasementWindow => WINDOW_KEY,
            OpeningKind::Door | OpeningKind::Garage => DOOR_KEY,
        };
        r.add_at(
            key,
            f64::from(*under),
            Case {
                value: f64::from(*under),
                at: [f64::from(at[0]), f64::from(at[1])],
                osm: 0,
                note: format!("{kind:?} {under:.2} m under the drawn ground"),
            },
            Place::Point,
        );
    }
    for (at, tall, over) in &c.base_places {
        r.add_at(
            BASE_KEY,
            f64::from(*tall),
            Case {
                value: f64::from(*tall),
                at: [f64::from(at[0]), f64::from(at[1])],
                osm: 0,
                note: format!(
                    "a plain base {tall:.2} m tall, {over:.2} m over a storey and the plinth"
                ),
            },
            Place::Point,
        );
    }
}

/// Why a package is refused (spec 4.8.11 (d): the classes
/// `building.window_buried`, `building.door_buried` and
/// `building.base_over_storey` fail the build), `None`: nothing found.
pub fn refusal(c: &BuriedCount) -> Option<String> {
    let mut why = Vec::new();
    if c.window_buried > 0 || c.door_buried > 0 {
        why.push(format!(
            "{} windows and {} doors under the drawn ground",
            c.window_buried, c.door_buried
        ));
    }
    if c.base_over > 0 {
        why.push(format!(
            "{} walls with a plain base taller than a storey and the plinth",
            c.base_over
        ));
    }
    (!why.is_empty()).then(|| {
        format!(
            "{} (spec 4.8.11; `world-builder buildings-check` lists them)",
            why.join(", ")
        )
    })
}

/// Refuses a package with a finding of [`refusal`] (spec 4.8.11 (d)):
/// exits with 1.
pub fn enforce(c: &BuriedCount) {
    if let Some(why) = refusal(c) {
        eprintln!("error: {why}");
        std::process::exit(1);
    }
}

/// Measures `pkg` and adds its findings to `r` (the build's checks).
pub fn check(pkg: &WorldPackage, r: &mut LintReport) {
    let c = measure(pkg, HouseDrawing::PerSide);
    add_findings(&c, r);
}

/// `world-builder buildings-check`: the counts and the worst places.
pub fn run(world: &Path, legacy: bool, near: Option<(&str, f32)>, top: usize) {
    let pkg = crate::read_package(world);
    let proj = pkg.projection();
    let print = |c: &BuriedCount| {
        for (at, under, kind) in c.places.iter().take(top) {
            let (lat, lon) = proj.unproject([f64::from(at[0]), f64::from(at[1])]);
            println!(
                "  {kind:?} {under:.2} m under the ground at ({:.1}, {:.1}) {lat:.5},{lon:.5}",
                at[0], at[1]
            );
        }
        for (at, tall, over) in c.base_places.iter().take(top) {
            let (lat, lon) = proj.unproject([f64::from(at[0]), f64::from(at[1])]);
            println!(
                "  base {tall:.2} m tall, {over:.2} m over, at ({:.1}, {:.1}) {lat:.5},{lon:.5}",
                at[0], at[1]
            );
        }
    };
    if let Some((at, radius)) = near {
        let p: Vec<f32> = at
            .split(',')
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        let [x, z] = p[..] else {
            eprintln!("--near wants X,Z in metres, got {at}");
            std::process::exit(2);
        };
        list_near(&pkg, [x, z], radius);
    }
    let c = measure(&pkg, HouseDrawing::PerSide);
    print(&c);
    if legacy {
        for d in [HouseDrawing::OneBase, HouseDrawing::Before] {
            print(&measure(&pkg, d));
        }
        let junctions = ocw_render::junction_mesh::PackageJunctions::new(&pkg);
        for d in [HouseDrawing::PerSide, HouseDrawing::OneBase] {
            let mut sum = [0usize; 3];
            for k in pkg.buildings.iter().flat_map(|b| b.keys()) {
                let t = tile_triangles(&pkg, *k, junctions.as_ref(), d);
                (0..3).for_each(|i| sum[i] += t[i]);
            }
            println!(
                "  triangles of the houses ({d:?}): near {}, mid {}, far {}",
                sum[0], sum[1], sum[2]
            );
        }
    }
    enforce(&c);
}

/// Lists the buildings within `radius` of `at`: their ground floor and what
/// set it, and per outer wall the ground in front and the tallest base, one
/// up to the ground floor and per side.
fn list_near(pkg: &WorldPackage, at: [f32; 2], radius: f32) {
    let junctions = ocw_render::junction_mesh::PackageJunctions::new(pkg);
    let windows = &ocw_render::house_style::STYLES.windows;
    let mut tri = [[0usize; 3]; 2];
    for key in pkg.buildings.iter().flat_map(|b| b.keys()) {
        let s = pkg.tile_size_m;
        let far = |k: i32, v: f32| {
            let lo = k as f32 * s;
            (lo - v).max(v - lo - s).max(0.0)
        };
        if far(key.x, at[0]).hypot(far(key.z, at[1])) > radius {
            continue;
        }
        for (i, d) in [HouseDrawing::OneBase, HouseDrawing::PerSide]
            .into_iter()
            .enumerate()
        {
            let t = tile_triangles(pkg, *key, junctions.as_ref(), d);
            (0..3).for_each(|j| tri[i][j] += t[j]);
        }
        with_tile_houses(
            pkg,
            *key,
            junctions.as_ref(),
            HouseDrawing::PerSide,
            |bs, specs, ground| {
                let height =
                    |x: f32, z: f32| ground.height(f64::from(x), f64::from(z)).map(|h| h as f32);
                for (j, b) in bs.iter().enumerate() {
                    let n = b.outline.len() as f32;
                    let c = b
                        .outline
                        .iter()
                        .fold([0.0, 0.0], |c, p| [c[0] + p[0] / n, c[1] + p[1] / n]);
                    if (c[0] - at[0]).hypot(c[1] - at[1]) > radius {
                        continue;
                    }
                    let (h, site) = (&specs.specs[j], specs.site(j));
                    println!(
                        "building ({:.1}, {:.1}) {:?} levels {:?} parts {}: base_y {:.1}, eave {:.1} -> drawn {:.1}; ground floor {:.1} (raise {:.2}), {} storeys of {:.2} m; road wall {:?}, door {:?}",
                        c[0],
                        c[1],
                        b.kind,
                        b.tags.levels,
                        b.parts.list.len(),
                        b.base_y,
                        b.eave_y,
                        h.eave_y,
                        h.ground_y,
                        h.footing.raise,
                        h.levels,
                        h.storey_h,
                        site.and_then(|s| s.road_wall()),
                        h.footing.door,
                    );
                    println!("  outline {:?}", b.outline);
                    if let Some(g) = h.footing.garage {
                        println!(
                            "  garage {:?} on wall {} at {:.1} m, {:.1} m below the ground floor",
                            g.kind,
                            g.wall,
                            g.at_m,
                            h.ground_y - g.bottom,
                        );
                    }
                    let mut one = *h;
                    one.footing.per_side = false;
                    let tallest = |h: &ocw_render::house_style::HouseSpec, wall: usize| {
                        let plans = wall_plans(&b.outline, &b.holes, h, windows, site);
                        base_pieces(&plans, h, site)
                            .iter()
                            .filter(|p| p.ring == 0 && p.wall == wall)
                            .filter_map(|p| base_top_over_ground(&b.outline, p, h, &height))
                            .fold(0.0, f32::max)
                    };
                    let plans = wall_plans(&b.outline, &b.holes, h, windows, site);
                    for (w, g) in site.iter().flat_map(|s| s.rings[0].iter().enumerate()) {
                        let Some((lo, hi)) = g.span(0.0, g.len) else {
                            continue;
                        };
                        println!(
                            "  wall {w}: {:.1} m, ground {lo:.1} .. {hi:.1}, road {:?}, base {:.1} -> {:.1} m",
                            g.len,
                            site.and_then(|s| s.road_m[w]),
                            tallest(&one, w),
                            tallest(h, w),
                        );
                        if let Some(p) = plans.iter().find(|p| p.ring == 0 && p.wall == w) {
                            let l = &p.plan.lower;
                            println!(
                                "    {} bays; storeys below {:?}, with windows {:?}; basement windows in bays {:?}",
                                p.plan.count,
                                l.iter().map(|l| l.down).collect::<Vec<_>>(),
                                l.iter().map(|l| l.shown).collect::<Vec<_>>(),
                                p.plan.basement,
                            );
                        }
                    }
                }
            },
        );
    }
    println!(
        "triangles of the houses' tiles (near, mid, far): {:?} -> {:?}",
        tri[0], tri[1]
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A buried door refuses the package like a buried window (spec 4.8.11
    /// (d)); nothing buried passes.
    #[test]
    fn a_buried_door_or_window_fails_the_build() {
        let clean = BuriedCount {
            buildings: 3,
            windows: 20,
            doors: 3,
            ..Default::default()
        };
        assert_eq!(refusal(&clean), None);
        let door = BuriedCount {
            door_buried: 1,
            ..clean.clone()
        };
        assert!(refusal(&door).unwrap().contains("1 doors"));
        let window = BuriedCount {
            window_buried: 2,
            ..clean
        };
        assert!(refusal(&window).unwrap().contains("2 windows"));
        let base = BuriedCount {
            window_buried: 0,
            base_over: 4,
            base_places: vec![([1.0, 2.0], 18.0, 14.7)],
            ..window
        };
        assert!(refusal(&base).unwrap().contains("4 walls"));
        let mut r = LintReport::default();
        add_findings(&base, &mut r);
        assert_eq!(r.tallies[BASE_KEY].count, 1);
    }
}
