//! `world-builder fences-check`: no fence in a fence (the world-building rule
//! of 2026-12-24, spec 14 Phase 12, 12B): no barrier – fence, wall, hedge,
//! guard rail, gate – stands in or on another one. Measured on the obstacles
//! as every reader takes them (`ocw_world::obstacles::resolved_tile`: the
//! gates set in their lines, one of two lines on each other), so a package
//! built before the rule passes without a rebuild; what it holds as stored
//! is listed beside it. `walls-check` runs it too, and with it `check`,
//! `verify`, `publish`, the build scripts and the build's last check (I23
//! `occupancy.barrier_in_barrier`, a gate at 0).

use std::collections::BTreeMap;
use std::path::Path;

use ocw_world::WorldPackage;
use ocw_world::obstacles::{InBarrier, Obstacles, as_read, barriers_in_barriers};
use ocw_worldgen::lint::{Case, Found, LintReport, Place};

/// The lint key.
pub const KEY: &str = "occupancy.barrier_in_barrier";

/// The barriers in barriers of a package.
#[derive(Debug, Default)]
pub struct Fences {
    /// As the apps draw and hit them: must be none.
    pub read: Vec<InBarrier>,
    /// As stored: opened when read.
    pub stored: Vec<InBarrier>,
}

pub fn measure(o: Option<&Obstacles>) -> Fences {
    o.map_or_else(Fences::default, |o| Fences {
        read: barriers_in_barriers(&as_read(o)),
        stored: barriers_in_barriers(o),
    })
}

fn by_kind(l: &[InBarrier]) -> String {
    let mut n: BTreeMap<&str, usize> = BTreeMap::new();
    for b in l {
        *n.entry(&b.what).or_default() += 1;
    }
    let mut n: Vec<_> = n.into_iter().collect();
    n.sort_by_key(|(k, n)| (std::cmp::Reverse(*n), *k));
    let n: Vec<String> = n.iter().map(|(k, n)| format!("{k} {n}")).collect();
    if n.is_empty() {
        String::new()
    } else {
        format!(" ({})", n.join(", "))
    }
}

impl Fences {
    /// The check's line.
    pub fn line(&self) -> String {
        format!(
            "barriers in barriers: {}{} as drawn and hit; {}{} as stored, opened when read",
            self.read.len(),
            by_kind(&self.read),
            self.stored.len(),
            by_kind(&self.stored)
        )
    }

    /// The first `list` places of `of`.
    pub fn cases(pkg: &WorldPackage, of: &[InBarrier], list: usize) -> String {
        let proj = pkg.projection();
        of.iter()
            .take(list)
            .map(|b| {
                let (lat, lon) = proj.unproject(b.at.map(f64::from));
                format!(
                    "  x {:.1} z {:.1} ({lat:.6},{lon:.6}) tile {},{}: {}, {:.1} m\n",
                    b.at[0], b.at[1], b.tile.x, b.tile.z, b.what, b.length_m
                )
            })
            .collect()
    }

    /// The findings of the build's last check.
    pub fn findings(&self, r: &mut LintReport) {
        for b in &self.read {
            r.found.push(Found {
                key: KEY.into(),
                amount: b.length_m,
                case: Case {
                    value: b.length_m,
                    at: b.at.map(f64::from),
                    osm: 0,
                    note: b.what.clone(),
                },
                place: Place::Point,
            });
        }
    }
}

/// `fences-check`: exits 1 on a barrier in a barrier; `stored` lists the
/// places as stored (what the readers opened).
pub fn run(world: &Path, list: usize, report_only: bool, stored: bool) {
    let pkg = crate::lod_cmd::read_world(world).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    let t = std::time::Instant::now();
    let f = measure(pkg.obstacles.as_ref());
    println!("{}: {}", world.display(), f.line());
    println!("  checked in {:.2} s", t.elapsed().as_secs_f64());
    if let Some(o) = &pkg.obstacles {
        // What the opening costs a reader, tile by tile.
        let (mut most, mut sum) = (0.0f64, 0.0);
        for k in o.tiles.keys() {
            let t = std::time::Instant::now();
            let r = ocw_world::obstacles::resolved_tile(o, *k);
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            drop(r);
            sum += ms;
            most = most.max(ms);
        }
        println!(
            "  opening the lines when read: {:.3} ms a tile ({} tiles, at most {most:.2} ms)",
            sum / o.tiles.len().max(1) as f64,
            o.tiles.len()
        );
    }
    print!("{}", Fences::cases(&pkg, &f.read, list));
    if stored {
        println!("  as stored:");
        print!("{}", Fences::cases(&pkg, &f.stored, list));
    }
    if !f.read.is_empty() && !report_only {
        refuse(world, &f);
    }
}

pub fn refuse(world: &Path, f: &Fences) -> ! {
    eprintln!(
        "{}: {} barrier(s) standing in or on another one – no fence in a fence: a gate opens its line, two lines on each other are one (world-builder fences-check)",
        world.display(),
        f.read.len()
    );
    std::process::exit(1);
}
