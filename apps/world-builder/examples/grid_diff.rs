//! Compares two grid versions file for file (spec 4.7.3 Q7 (C), pass 3: a
//! region's grid cut from the whole package against the one cut from its
//! pieces with `world-builder grid --roads FILE --piece …`).
//!
//!   cargo run --release -p world-builder --example grid_diff -- A_DIR B_DIR
//!
//! Prints the zones' entries (frame, header, the lists of tiles and
//! blocks), every file that is only in one version, and for every file
//! that differs: a tile's parts (record, sections by tag, orthophotos), a
//! block's sections by tag – and for a differing traffic section (`TRFC`)
//! what differs in it (rules, signals, stops, bus lines, car parks).
//! Exit 0 when every file is byte-identical, 1 otherwise.
use std::collections::BTreeMap;
use std::path::Path;

use ocw_world::WorldPackage;
use ocw_world::grid::files::{GridIndex, INDEX_FILE, read_block, read_tile_head};
use ocw_world::package::section_list;

fn index(dir: &Path) -> GridIndex {
    let p = dir.join(INDEX_FILE);
    let t = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    GridIndex::parse(&t).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn read(dir: &Path, path: &str) -> Vec<u8> {
    let p = dir.join(path);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// The sections of a package's bytes by tag.
fn sections(pkg: &[u8]) -> BTreeMap<String, Vec<u8>> {
    section_list(pkg)
        .unwrap_or_default()
        .into_iter()
        .map(|(t, r)| (String::from_utf8_lossy(&t).into_owned(), pkg[r].to_vec()))
        .collect()
}

/// A block file as a package (header and sections) and its bytes.
fn block_package(bytes: &[u8]) -> (Vec<u8>, WorldPackage) {
    let f = read_block(bytes).expect("a block file");
    let mut b = f.header.to_vec();
    b.extend_from_slice(f.sections);
    let p = WorldPackage::from_bytes(&b).expect("the block's package");
    (b, p)
}

fn traffic_diff(a: &WorldPackage, b: &WorldPackage) -> String {
    let (Some(x), Some(y)) = (a.traffic.as_deref(), b.traffic.as_deref()) else {
        return "one side has none".into();
    };
    let mut out = Vec::new();
    let rules = x
        .edges
        .iter()
        .filter(|(k, v)| y.edges.get(k) != Some(v))
        .count();
    if rules > 0 || x.edges.len() != y.edges.len() {
        out.push(format!(
            "rules: {} vs {} edges, {rules} differ",
            x.edges.len(),
            y.edges.len()
        ));
    }
    if x.controls != y.controls {
        out.push(format!(
            "signals: {} vs {}",
            x.controls.len(),
            y.controls.len()
        ));
    }
    if x.stops != y.stops {
        let set = |v: &[ocw_world::traffic::BusStop]| {
            let mut s: Vec<String> = v.iter().map(|s| format!("{s:?}")).collect();
            s.sort();
            s
        };
        out.push(format!(
            "bus stops: {} vs {} ({})",
            x.stops.len(),
            y.stops.len(),
            if set(&x.stops) == set(&y.stops) {
                "the same stops in another order"
            } else {
                "different stops"
            }
        ));
    }
    if x.bus_routes != y.bus_routes {
        let ids = |v: &[ocw_world::traffic::BusRoute]| {
            v.iter()
                .map(|r| r.osm_relation)
                .collect::<std::collections::BTreeSet<_>>()
        };
        let (ia, ib) = (ids(&x.bus_routes), ids(&y.bus_routes));
        let same = x
            .bus_routes
            .iter()
            .filter(|r| y.bus_routes.contains(r))
            .count();
        out.push(format!(
            "bus lines: {} vs {} ({} identical, {} only in the first, {} only in the second)",
            x.bus_routes.len(),
            y.bus_routes.len(),
            same,
            ia.difference(&ib).count(),
            ib.difference(&ia).count()
        ));
    }
    if x.parking != y.parking {
        out.push(format!(
            "car parks: {} vs {}",
            x.parking.len(),
            y.parking.len()
        ));
    }
    out.join("; ")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [a, b] = &args[..] else {
        eprintln!("usage: grid_diff A_DIR B_DIR");
        std::process::exit(2);
    };
    let (da, db) = (Path::new(a), Path::new(b));
    let (ia, ib) = (index(da), index(db));
    let mut same_files = 0usize;
    let mut differ = 0usize;
    for za in &ia.zones {
        let Some(zb) = ib.zone(&za.zone) else {
            println!("zone {}: only in {a}", za.zone);
            differ += 1;
            continue;
        };
        let head = |z: &ocw_world::grid::files::ZoneEntry| {
            (
                z.easting0,
                z.northing0,
                z.name.clone(),
                z.origin,
                z.tile_size_m,
                z.samples,
            )
        };
        println!(
            "zone {}: {} tiles and {} blocks vs {} tiles and {} blocks; frame and header {}; the zone's index entry {}",
            za.zone,
            za.tiles.len(),
            za.blocks.len(),
            zb.tiles.len(),
            zb.blocks.len(),
            if head(za) == head(zb) {
                "equal"
            } else {
                "DIFFER"
            },
            if za == zb { "identical" } else { "differs" }
        );
        let files = |z: &ocw_world::grid::files::ZoneEntry| -> BTreeMap<String, (bool, String)> {
            z.tiles
                .iter()
                .map(|t| (t.path.clone(), (false, t.sha256.to_string())))
                .chain(
                    z.blocks
                        .iter()
                        .map(|b| (b.path.clone(), (true, b.sha256.to_string()))),
                )
                .collect()
        };
        let (fa, fb) = (files(za), files(zb));
        for p in fa.keys().filter(|p| !fb.contains_key(*p)) {
            println!("  {p}: only in {a}");
            differ += 1;
        }
        for p in fb.keys().filter(|p| !fa.contains_key(*p)) {
            println!("  {p}: only in {b}");
            differ += 1;
        }
        for (p, (block, sha)) in &fa {
            let Some((_, shb)) = fb.get(p) else { continue };
            let (ba, bb) = (read(da, p), read(db, p));
            if sha == shb && ba == bb {
                same_files += 1;
                continue;
            }
            differ += 1;
            if *block {
                let ((pa, ka), (pb, kb)) = (block_package(&ba), block_package(&bb));
                let (sa, sb) = (sections(&pa), sections(&pb));
                let mut tags: Vec<String> = sa
                    .keys()
                    .chain(sb.keys())
                    .filter(|t| sa.get(*t) != sb.get(*t))
                    .cloned()
                    .collect();
                tags.sort();
                tags.dedup();
                let header = pa[..pa.len().min(64)] != pb[..pb.len().min(64)];
                let mut what = tags.join(", ");
                if tags.iter().any(|t| t == "TRFC") {
                    what.push_str(&format!(" – TRFC: {}", traffic_diff(&ka, &kb)));
                }
                println!(
                    "  {p}: {} vs {} bytes; sections differ: {what}{}",
                    ba.len(),
                    bb.len(),
                    if header { "; header differs" } else { "" }
                );
            } else {
                let (ha, hb) = (
                    read_tile_head(&ba).expect("tile"),
                    read_tile_head(&bb).expect("tile"),
                );
                let parts: Vec<String> = ha
                    .parts
                    .iter()
                    .filter(|(t, x)| hb.part(t).map(|y| y.sha256) != Some(x.sha256))
                    .map(|(t, _)| String::from_utf8_lossy(t).into_owned())
                    .collect();
                println!(
                    "  {p}: {} vs {} bytes; parts differ: {}",
                    ba.len(),
                    bb.len(),
                    parts.join(", ")
                );
            }
        }
    }
    println!(
        "{same_files} files byte-identical, {differ} differ or are missing (grid.json itself: {})",
        if ia.zones == ib.zones {
            "the same zones"
        } else {
            "zones differ"
        }
    );
    std::process::exit(i32::from(differ > 0));
}
