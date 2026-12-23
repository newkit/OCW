//! The world check of buildings on slopes (spec 4.8.11 (d)): every window
//! and door of the houses as both apps draw them (`ocw_render::house_site`:
//! the ground floor at the entrance side, the base below, the window guard)
//! against the drawn ground. An opening more than 0.1 m under the ground
//! counts as `building.window_buried` / `building.door_buried` (safety,
//! I15: either fails the build, like `plants-check` refuses a plant on a
//! road), shown in the build dashboard's World quality panel. `world-builder buildings-check --world PKG` prints the
//! counts, also for the drawing before 4.8.11 (`--legacy`).

use std::path::Path;
use std::time::Instant;

use ocw_render::house_check::measure_package;
use ocw_render::house_site::{BuriedCount, OpeningKind};
use ocw_world::WorldPackage;
use ocw_worldgen::lint::{Case, LintReport, Place};

/// The lint keys.
pub const WINDOW_KEY: &str = "building.window_buried";
pub const DOOR_KEY: &str = "building.door_buried";

/// The measure's line for the build log.
pub fn summary(c: &BuriedCount, what: &str, secs: f64) -> String {
    format!(
        "buildings on slopes (4.8.11 (d), {what}): {} buildings, {} windows, {} doors; buried: {} windows, {} doors; in {secs:.1} s",
        c.buildings, c.windows, c.doors, c.window_buried, c.door_buried
    )
}

/// Measures `pkg` (drawn on sites, or as before) and prints one line.
pub fn measure(pkg: &WorldPackage, sited: bool) -> BuriedCount {
    let t = Instant::now();
    let c = measure_package(pkg, None, sited);
    let what = if sited {
        "as drawn"
    } else {
        "drawn as before 4.8.11"
    };
    println!("{}", summary(&c, what, t.elapsed().as_secs_f64()));
    c
}

/// The buried openings as findings of `r`.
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
}

/// Why a package is refused (spec 4.8.11 (d): the classes
/// `building.window_buried` and `building.door_buried` fail the build),
/// `None`: nothing buried.
pub fn refusal(c: &BuriedCount) -> Option<String> {
    (c.window_buried > 0 || c.door_buried > 0).then(|| {
        format!(
            "{} windows and {} doors under the drawn ground (spec 4.8.11 (d); `world-builder buildings-check` lists them)",
            c.window_buried, c.door_buried
        )
    })
}

/// Refuses a package with a buried window or door (spec 4.8.11 (d)):
/// exits with 1.
pub fn enforce(c: &BuriedCount) {
    if let Some(why) = refusal(c) {
        eprintln!("error: {why}");
        std::process::exit(1);
    }
}

/// Measures `pkg` and adds its findings to `r` (the build's checks).
pub fn check(pkg: &WorldPackage, r: &mut LintReport) {
    let c = measure(pkg, true);
    add_findings(&c, r);
}

/// `world-builder buildings-check`: the counts and the worst places.
pub fn run(world: &Path, legacy: bool, top: usize) {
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
    };
    let c = measure(&pkg, true);
    print(&c);
    if legacy {
        let old = measure(&pkg, false);
        print(&old);
    }
    enforce(&c);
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
    }
}
