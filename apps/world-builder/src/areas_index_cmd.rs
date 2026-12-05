//! `world-builder areas-index` (spec 4.7.4, milestone R-1): the area index
//! of the region picker from OSM's administrative boundaries and the
//! built worlds (packages until the global grid).
//!
//! ```text
//! world-builder areas-index --world PKG … --osm FILE.osm.pbf|FILE.osm … \
//!     [--levels assets/area-levels.toml] [--version 2026.12.05] [--key KEY] --out DIR
//! world-builder areas-index … --list-incomplete   # relation ids to fetch whole
//! ```
//!
//! Writes `DIR/areas.json` (signed with `--key`, else unsigned),
//! `DIR/areas.json.deflate` (the shipped form) and `DIR/areas-summary.txt`
//! (the tree with shares and sizes, also printed).

use std::path::{Path, PathBuf};

use ocw_world::area_index::{
    AREA_INDEX_DEFLATED_FILE, AREA_INDEX_FILE, AreaLevels, deflate_index, read_index,
};
use ocw_world::manifest::{SignedManifest, package_chunks};
use ocw_worldgen::admin_areas::{BoundaryData, IndexOptions, WorldInput, build_index, summary};

use crate::dist::{GENERATOR, date, sidecar};

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("{msg}");
    std::process::exit(1);
}

pub struct Args {
    pub worlds: Vec<PathBuf>,
    pub osm: Vec<PathBuf>,
    pub levels: PathBuf,
    pub version: Option<String>,
    pub margin_km: f64,
    pub min_built_km2: f64,
    pub key: Option<PathBuf>,
    pub out: PathBuf,
    pub list_incomplete: bool,
}

/// A package as the index needs it: its summary, and the tiles' chunk
/// sizes from its manifest (or from the file when the manifest does not
/// match it).
pub fn world_input(path: &Path) -> Result<WorldInput, String> {
    let s =
        ocw_world::summary::summarize_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let file = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let manifest = std::fs::read_to_string(sidecar(path))
        .ok()
        .and_then(|t| SignedManifest::parse(&t).ok())
        .map(|m| m.manifest);
    let entry = manifest
        .as_ref()
        .and_then(|m| m.file(file).cloned())
        .filter(|f| f.size == s.size_bytes && !f.chunks.is_empty());
    let chunks: Vec<(String, u64)> = match entry {
        Some(f) => f.chunks.iter().map(|c| (c.name.clone(), c.size)).collect(),
        None => {
            let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            package_chunks(&bytes)?
                .into_iter()
                .map(|(n, r)| (n, r.len() as u64))
                .collect()
        }
    };
    let mut tiles = Vec::new();
    let mut base = 0u64;
    for (name, size) in chunks {
        match name.strip_prefix("tile ").and_then(|t| t.split_once(',')) {
            Some((x, z)) => {
                let key = (
                    x.trim().parse().map_err(|_| format!("bad chunk {name}"))?,
                    z.trim().parse().map_err(|_| format!("bad chunk {name}"))?,
                );
                tiles.push((key, size));
            }
            None => base += size,
        }
    }
    let region = s
        .region
        .clone()
        .ok_or_else(|| format!("{}: no region (section REGN)", path.display()))?;
    let (id, version) = manifest.map_or_else(
        || (crate::dist::id_from_name(&s.name), 0),
        |m| (m.id, m.version),
    );
    let projection = s.projection();
    Ok(WorldInput {
        id,
        name: s.name,
        version,
        origin: s.origin,
        projection,
        tile_size_m: f64::from(s.tile_size_m),
        region,
        file_bytes: s.size_bytes,
        base_bytes: base,
        tiles,
    })
}

pub fn run(a: Args) {
    let levels_text = std::fs::read_to_string(&a.levels)
        .unwrap_or_else(|e| fail(format!("{}: {e}", a.levels.display())));
    let levels = AreaLevels::parse(&levels_text)
        .unwrap_or_else(|e| fail(format!("{}: {e}", a.levels.display())));
    let worlds: Vec<WorldInput> = a
        .worlds
        .iter()
        .map(|p| world_input(p).unwrap_or_else(|e| fail(e)))
        .collect();
    for w in &worlds {
        eprintln!(
            "world {} v{} ({}): {} tiles, {:.0} MB ({:.0} MB package-wide sections)",
            w.id,
            w.version,
            w.name,
            w.tiles.len(),
            w.file_bytes as f64 / 1e6,
            w.base_bytes as f64 / 1e6
        );
    }
    let t0 = std::time::Instant::now();
    let data = BoundaryData::read_files(&a.osm).unwrap_or_else(|e| fail(e));
    let (boundaries, incomplete) = data.boundaries();
    eprintln!(
        "{} boundaries assembled, {} incomplete, from {} files in {:.1} s",
        boundaries.len(),
        incomplete.len(),
        a.osm.len(),
        t0.elapsed().as_secs_f64()
    );
    let margin_m = a.margin_km * 1000.0;
    let pad = (margin_m + 2000.0) / 111_000.0;
    let boxes: Vec<[f64; 4]> = worlds
        .iter()
        .map(|w| {
            let r = &w.region;
            let k = pad / r.south.to_radians().cos().max(0.2);
            [r.south - pad, r.west - k, r.north + pad, r.east + k]
        })
        .collect();
    // The listed countries whose borders are complete: lower levels are
    // fetched only inside them (not the neighbours' districts).
    let countries: Vec<&ocw_worldgen::admin_areas::Boundary> = boundaries
        .iter()
        .filter(|b| b.admin_level() == Some(2))
        .filter(|b| {
            b.tag("ISO3166-1")
                .or_else(|| b.tag("ISO3166-1:alpha2"))
                .is_some_and(|iso| levels.country(iso.trim()).is_some())
        })
        .collect();
    let wanted: Vec<_> = incomplete
        .iter()
        .filter(|i| i.wanted(&levels, &boxes, &countries))
        .collect();
    if a.list_incomplete {
        for i in &wanted {
            eprintln!(
                "incomplete: relation {} {:?} admin_level {} ({} ways missing, {} open)",
                i.relation, i.name, i.admin_level, i.missing_ways, i.open_chains
            );
            println!("{}", i.relation);
        }
        return;
    }
    for i in &wanted {
        eprintln!(
            "warning: relation {} {:?} (admin_level {}) is incomplete in the sources ({} ways missing, {} open) – fetch it whole (--list-incomplete)",
            i.relation, i.name, i.admin_level, i.missing_ways, i.open_chains
        );
    }
    let created = ocw_worldstore::now_unix_s();
    let opts = IndexOptions {
        world_version: a
            .version
            .clone()
            .unwrap_or_else(|| date(created).replace('-', ".")),
        created_unix_s: created,
        generator: GENERATOR.into(),
        margin_m,
        min_built_km2: a.min_built_km2,
        ..IndexOptions::default()
    };
    let t1 = std::time::Instant::now();
    let (index, notes) =
        build_index(&levels, &boundaries, &worlds, &opts).unwrap_or_else(|e| fail(e));
    eprintln!("measured in {:.1} s", t1.elapsed().as_secs_f64());
    for n in &notes {
        eprintln!("note: {n}");
    }
    let json = match &a.key {
        Some(k) => {
            let key = ocw_worldstore::keys::read_signing_key(k).unwrap_or_else(|e| fail(e));
            index.to_signed_json(&key)
        }
        None => index.to_unsigned_json(),
    };
    let z = deflate_index(&json);
    // Read back what is written: the format round-trips.
    let back = read_index(&z).unwrap_or_else(|e| fail(format!("written index unreadable: {e}")));
    // (Floats may differ in the last bit after a JSON round trip.)
    let ids = |i: &ocw_world::area_index::AreaIndex| -> Vec<(String, Option<String>, usize)> {
        i.areas
            .iter()
            .map(|a| {
                (
                    a.id.clone(),
                    a.parent.clone(),
                    a.tiles.iter().map(|t| t.tiles.len()).sum(),
                )
            })
            .collect()
    };
    if ids(&back.index) != ids(&index) || back.index.worlds.len() != index.worlds.len() {
        fail("the written index does not read back as written");
    }
    std::fs::create_dir_all(&a.out).unwrap_or_else(|e| fail(format!("{}: {e}", a.out.display())));
    let text = summary(&index);
    let points: usize = index
        .areas
        .iter()
        .flat_map(|ar| &ar.outline)
        .map(ocw_world::area_index::Polygon::points)
        .sum();
    let head = format!(
        "Area index {} ({}), {} areas, {} ready-made regions, outlines {points} points; {} bytes JSON, {} deflated; {}\n",
        index.world_version,
        if a.key.is_some() {
            "signed"
        } else {
            "unsigned"
        },
        index.areas.len(),
        index.ready_made.len(),
        json.len(),
        z.len(),
        index.attribution[0]
            .notice
            .split('.')
            .next()
            .unwrap_or_default(),
    );
    for (name, bytes) in [
        (AREA_INDEX_FILE, json.as_bytes()),
        (AREA_INDEX_DEFLATED_FILE, z.as_slice()),
        ("areas-summary.txt", format!("{head}{text}").as_bytes()),
    ] {
        let p = a.out.join(name);
        std::fs::write(&p, bytes).unwrap_or_else(|e| fail(format!("{}: {e}", p.display())));
    }
    print!("{head}{text}");
}
