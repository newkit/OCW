//! Open seams in the drawn carriageway of the shipped worlds (spec 4.4
//! *Road surface without holes*; bug 2026-12-21 in Andorra: "there are
//! some very thin gaps in the road, i assume this comes from the junction
//! stitched to the road").
//!
//! Each package's tiles are meshed as the renderer meshes them and the
//! carriageway is checked for edges that should be shared but are not
//! (`ocw_render::road_seams`): T-vertices and corners a hair apart, which
//! the rasteriser draws as hairline cracks. Fails when the open seams at
//! junction surfaces come back ([`MAX_AT_JUNCTIONS_PER_10K`]).
//!
//! Packages: `OCW_SEAMS_WORLD=a.ocwpkg[:b.ocwpkg…]`, else the shipped
//! worlds under `data/` (`andorra`, `pilot/liechtenstein`) where present;
//! skipped without any. A sample of tiles by default (the most road, plus
//! a spread over the package); `OCW_SEAMS_FULL=1` checks every tile,
//! `OCW_SEAMS_REPORT=1` only prints.
//!
//! Run: `cargo test --release -p ocw-render --test road_seams -- --nocapture`.

use std::collections::BTreeSet;
use std::path::PathBuf;

use bevy::math::Vec3;
use ocw_render::road_seams::package_seams;
use ocw_world::WorldPackage;
use ocw_world::package::TileKey;

const SAMPLE_TILES: usize = 6;
/// At most this many open seam edges at junction surfaces per 10,000
/// carriageway triangles (2026-12-21, all tiles: before the stitching
/// Andorra's grid piece 30, Liechtenstein's 36, the older packages 100 and
/// 112; after it 0.97, 1.59, 0.80 and 0.19 – gaps wider than the
/// stitching's 5 mm, spec 4.4 *No cracks at the seams*).
const MAX_AT_JUNCTIONS_PER_10K: f64 = 2.0;

fn worlds() -> Vec<PathBuf> {
    if let Ok(v) = std::env::var("OCW_SEAMS_WORLD") {
        return v.split(':').map(PathBuf::from).collect();
    }
    let data = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data");
    ["andorra/andorra.ocwpkg", "pilot/liechtenstein.ocwpkg"]
        .iter()
        .map(|p| data.join(p))
        .filter(|p| p.exists())
        .collect()
}

fn strip_len(p: &[[f32; 3]]) -> f32 {
    p.windows(2)
        .map(|w| Vec3::from(w[0]).distance(Vec3::from(w[1])))
        .sum()
}

#[test]
fn no_open_seams_at_junction_surfaces_in_the_shipped_worlds() {
    let full = std::env::var("OCW_SEAMS_FULL").is_ok_and(|v| v == "1");
    let report = std::env::var("OCW_SEAMS_REPORT").is_ok_and(|v| v == "1");
    let mut failed = Vec::new();
    for path in worlds() {
        let bytes = std::fs::read(&path).expect("package");
        let pkg = WorldPackage::from_bytes(&bytes).expect("readable package");
        drop(bytes);
        let probed: Option<BTreeSet<TileKey>> = (!full).then(|| {
            let mut by_road: Vec<(f32, TileKey)> = pkg
                .tiles
                .values()
                .map(|t| (t.roads.iter().map(|s| strip_len(&s.points)).sum(), t.key))
                .collect();
            by_road.sort_by(|a, b| b.0.total_cmp(&a.0));
            let mut set: BTreeSet<TileKey> =
                by_road.iter().take(SAMPLE_TILES).map(|x| x.1).collect();
            let step = (by_road.len() / SAMPLE_TILES).max(1);
            set.extend(by_road.iter().step_by(step).take(SAMPLE_TILES).map(|x| x.1));
            set
        });
        let tiles = package_seams(&pkg, probed.as_ref());
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let (tris, boundary, open, at) = tiles.iter().fold((0, 0, 0, 0), |a, t| {
            (
                a.0 + t.seams.triangles,
                a.1 + t.seams.boundary,
                a.2 + t.seams.open.len(),
                a.3 + t.at_junctions,
            )
        });
        println!(
            "{name}: {} tiles, {tris} carriageway triangles, {boundary} boundary edges, \
             {open} open seam edges, {at} of them at junction surfaces",
            tiles.len()
        );
        // How wide the open seams are.
        let mut hist = [0usize; 4];
        for g in tiles.iter().flat_map(|t| &t.seams.gaps) {
            hist[if *g < 1e-4 {
                0
            } else if *g < 0.003 {
                1
            } else if *g < 0.01 {
                2
            } else {
                3
            }] += 1;
        }
        println!(
            "  widths: {} T-vertices, {} under 3 mm, {} 3 mm - 1 cm, {} 1 cm or more",
            hist[0], hist[1], hist[2], hist[3]
        );
        let mut worst: Vec<_> = tiles.iter().filter(|t| !t.seams.open.is_empty()).collect();
        worst.sort_by_key(|t| std::cmp::Reverse(t.seams.open.len()));
        for t in worst.iter().take(8) {
            println!(
                "  tile {},{}: {} open ({} at junctions), e.g. ({:.2}, {:.2}, {:.2})",
                t.key.x,
                t.key.z,
                t.seams.open.len(),
                t.at_junctions,
                t.seams.open[0][0],
                t.seams.open[0][1],
                t.seams.open[0][2]
            );
        }
        let per_10k = at as f64 * 1e4 / tris.max(1) as f64;
        if per_10k > MAX_AT_JUNCTIONS_PER_10K {
            failed.push(format!(
                "{name}: {at} open seam edges at junction surfaces ({per_10k:.2} per 10,000 carriageway triangles)"
            ));
        }
    }
    if !report {
        assert!(failed.is_empty(), "{failed:?}");
    }
}
