//! `world-builder grid` (spec 4.7.4 S-3a, migration step 3): cuts UTM
//! packages into the global grid's files – `.ocwtile` per 1 km tile and
//! `.ocwblock` per 16 x 16 km graph block, with the version index
//! `grid.json` – written beside the packages, which stay as they are.
//! `--measure` only counts and sizes the graph blocks, also of a package
//! built with the local rule (its graph reprojected to the UTM zone of its
//! origin for the count).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ocw_world::WorldPackage;
use ocw_world::geo::{Projection, UtmFrame};
use ocw_world::graph::RoadGraph;
use ocw_world::grid::files::{GridIndex, INDEX_FILE, INDEX_FORMAT, ZoneEntry, grid_files};

/// Writes the grid files of `worlds` (one UTM package per zone) into `out`.
pub fn run(worlds: &[PathBuf], out: &Path, version: &str) -> Result<(), String> {
    let mut zones: Vec<ZoneEntry> = Vec::new();
    let mut sources = Vec::new();
    let (mut n_files, mut n_bytes) = (0usize, 0u64);
    for w in worlds {
        let pkg = read(w)?;
        let t0 = std::time::Instant::now();
        let (zone, files) = grid_files(&pkg).map_err(|e| format!("{}: {e}", w.display()))?;
        if zones.iter().any(|z| z.zone == zone.zone) {
            return Err(format!(
                "{}: a second package of zone {} (one package per zone for now)",
                w.display(),
                zone.zone
            ));
        }
        for (path, bytes) in &files {
            let p = out.join(path);
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
            }
            std::fs::write(&p, bytes).map_err(|e| format!("{}: {e}", p.display()))?;
            n_bytes += bytes.len() as u64;
        }
        n_files += files.len();
        println!(
            "{}: zone {}, {} tiles, {} graph blocks, cut in {:.1} s",
            w.display(),
            zone.zone,
            zone.tiles.len(),
            zone.blocks.len(),
            t0.elapsed().as_secs_f64()
        );
        print_blocks(&zone);
        sources.push(pkg.name.clone());
        zones.push(zone);
    }
    let index = GridIndex {
        format: INDEX_FORMAT,
        version: version.into(),
        source: sources.join(" + "),
        zones,
    };
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let p = out.join(INDEX_FILE);
    std::fs::write(&p, index.to_json()).map_err(|e| format!("{}: {e}", p.display()))?;
    println!(
        "wrote {n_files} grid files ({:.1} MB) and {} into {} (version {version}; for tests: ride it with --world {})",
        n_bytes as f64 / 1e6,
        INDEX_FILE,
        out.display(),
        out.display()
    );
    Ok(())
}

fn read(w: &Path) -> Result<WorldPackage, String> {
    let bytes = std::fs::read(w).map_err(|e| format!("{}: {e}", w.display()))?;
    WorldPackage::from_bytes(&bytes).map_err(|e| format!("{}: {e}", w.display()))
}

fn print_blocks(zone: &ZoneEntry) {
    let tile_bytes: u64 = zone.tiles.iter().map(|t| t.size).sum();
    let block_bytes: u64 = zone.blocks.iter().map(|b| b.size).sum();
    for b in &zone.blocks {
        println!(
            "  block {}: {} tiles, {:.2} MB",
            b.name,
            b.tiles,
            b.size as f64 / 1e6
        );
    }
    println!(
        "  tiles {:.1} MB in {} files (largest {:.2} MB), blocks {:.1} MB",
        tile_bytes as f64 / 1e6,
        zone.tiles.len(),
        zone.tiles.iter().map(|t| t.size).max().unwrap_or(0) as f64 / 1e6,
        block_bytes as f64 / 1e6
    );
}

/// Counts and sizes the graph blocks of `world`'s road graph without
/// writing files. A local-rule package's graph is reprojected to the UTM
/// zone of its origin first (the frame on the kilometre lines nearest it).
pub fn measure(world: &Path) -> Result<(), String> {
    let pkg = read(world)?;
    let g = pkg.graph.as_deref().cloned().unwrap_or_default();
    let proj = pkg.projection();
    let (frame, g, how) = match proj {
        Projection::Utm(u) if ocw_world::grid::on_grid(&u) => (u, g, "UTM build"),
        _ => {
            let (lat, lon) = pkg.origin;
            let u = UtmFrame::around(lat, lon);
            let to = Projection::Utm(u);
            (
                u,
                reproject(&g, &proj, &to),
                "local rule, graph reprojected",
            )
        }
    };
    let t0 = std::time::Instant::now();
    let blocks = ocw_world::grid::cut::cut_graph(&g, &frame);
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    let mut whole = Vec::new();
    ocw_world::package::write_graph(&g, &mut whole);
    println!(
        "{} ({how}, zone {}): {} vertices, {} edges, graph {:.1} MB; {} graph blocks, cut in {ms:.0} ms",
        pkg.name,
        frame.zone.label(),
        g.vertices.len(),
        g.edges.len(),
        whole.len() as f64 / 1e6,
        blocks.len()
    );
    let mut rows: BTreeMap<String, (usize, usize, usize, usize)> = BTreeMap::new();
    let mut total = 0usize;
    for (b, bg) in &blocks {
        let mut bytes = Vec::new();
        ocw_world::package::write_graph(&bg.graph, &mut bytes);
        let mut cut = Vec::new();
        ocw_world::grid::cut::write_cut(&bg.info, &mut cut);
        let pieces = bg.info.edges.iter().filter(|(_, _, n)| *n > 1).count();
        total += bytes.len() + cut.len();
        rows.insert(
            b.name(),
            (bg.graph.edges.len(), pieces, bytes.len(), cut.len()),
        );
    }
    for (name, (edges, pieces, bytes, cut)) in &rows {
        println!(
            "  block {name}: {edges} edges ({pieces} cut pieces), graph {:.2} MB + cut record {:.2} MB",
            *bytes as f64 / 1e6,
            *cut as f64 / 1e6
        );
    }
    println!(
        "  blocks' graphs together {:.1} MB ({:.2} x the whole graph)",
        total as f64 / 1e6,
        total as f64 / whole.len().max(1) as f64
    );
    Ok(())
}

fn reproject(g: &RoadGraph, from: &Projection, to: &Projection) -> RoadGraph {
    let map = |p: [f64; 2]| {
        let (lat, lon) = from.unproject(p);
        to.project(lat, lon)
    };
    let mut out = g.clone();
    for v in &mut out.vertices {
        *v = map(*v);
    }
    for e in &mut out.edges {
        for p in &mut e.points {
            *p = map(*p);
        }
        // The ends equal their vertices exactly, as built.
        if let (Some(a), Some(b)) = (
            out.vertices.get(e.from.0 as usize),
            out.vertices.get(e.to.0 as usize),
        ) {
            e.points[0] = *a;
            *e.points.last_mut().expect("two points") = *b;
        }
    }
    out
}
