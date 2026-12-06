//! The incremental world build (spec 4.7.4 S-3d): `osm-changes` (the
//! changed OSM objects between two builds with their geometry),
//! `grid-update` (a new grid version from the previous one: the dirty
//! tiles and their graph blocks cut from the new build, every other file
//! kept, with `--verify` the determinism check against a full cut) and
//! `grid-compare` (two versions file by file: what changed, what a rider
//! downloads).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use ocw_world::WorldPackage;
use ocw_world::graph::RoadGraph;
use ocw_world::grid::files::{
    BlockEntry, GridIndex, INDEX_FILE, INDEX_FORMAT, TileEntry, ZoneEntry, grid_files,
    grid_files_update,
};
use ocw_world::grid::{GridBlock, GridTile};
use ocw_world::lod::index::{LOD_INDEX_FILE, LodIndex};
use ocw_world::package::TileKey;
use ocw_worldgen::incremental::{Change, Dirty, DirtyReason, DirtyRule, dirty_tiles, everything};
use ocw_worldgen::osm_changes::{Changes, Shape};
use serde_json::json;

fn read_pkg(w: &Path) -> Result<WorldPackage, String> {
    let bytes = std::fs::read(w).map_err(|e| format!("{}: {e}", w.display()))?;
    WorldPackage::from_bytes(&bytes).map_err(|e| format!("{}: {e}", w.display()))
}

fn read_text(p: &Path) -> Result<String, String> {
    std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn write(p: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    std::fs::write(p, bytes).map_err(|e| format!("{}: {e}", p.display()))
}

/// A file of the previous version into the new one: a hard link where the
/// file system allows (the same bytes, no copy), else a copy.
fn keep(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let _ = std::fs::remove_file(to);
    if std::fs::hard_link(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("{} -> {}: {e}", from.display(), to.display()))
}

/// `world-builder osm-changes`.
pub fn osm_changes(
    old: &[PathBuf],
    new: &[PathBuf],
    osc: &[PathBuf],
    out: &Path,
) -> Result<(), String> {
    let t0 = Instant::now();
    let c = ocw_worldgen::osm_changes::changes(old, new, osc)?;
    write(out, c.to_json().as_bytes())?;
    let by = |k: &str| c.objects.iter().filter(|o| o.kind == k).count();
    println!(
        "osm-changes ({}): {} changed ids ({} nodes, {} ways, {} relations; {} created, {} modified, {} deleted); {} objects the build can see ({} nodes, {} ways, {} relations), {} it cannot; {:.1} s -> {}",
        c.source,
        c.ids.len(),
        c.ids.nodes.len(),
        c.ids.ways.len(),
        c.ids.relations.len(),
        c.ids.created,
        c.ids.modified,
        c.ids.deleted,
        c.objects.len(),
        by("node"),
        by("way"),
        by("relation"),
        c.unseen,
        t0.elapsed().as_secs_f64(),
        out.display()
    );
    Ok(())
}

/// The changes in the package's metres: all of them, and those that can
/// move a road's heights (`--area` boxes count as both).
pub fn project_changes(
    changes: &Changes,
    areas: &[(f64, f64, f64, f64)],
    pkg: &WorldPackage,
) -> (Vec<Change>, Vec<Change>) {
    let proj = pkg.projection();
    let p = |pts: &[(f64, f64)]| -> Vec<[f64; 2]> {
        pts.iter()
            .map(|&(lat, lon)| proj.project(lat, lon))
            .collect()
    };
    let (mut out, mut roads) = (Vec::new(), Vec::new());
    for o in &changes.objects {
        for s in &o.shapes {
            let mut add = |c: Change| {
                if o.roads {
                    roads.push(c.clone());
                }
                out.push(c);
            };
            match s {
                Shape::Points(v) => v.iter().for_each(|&q| add(Change::Line(p(&[q])))),
                Shape::Line(v) => add(Change::Line(p(v))),
                Shape::Area(v) => add(Change::Area(p(v))),
            }
        }
    }
    for &(s, w, n, e) in areas {
        let c = Change::Area(p(&[(s, w), (s, e), (n, e), (n, w)]));
        roads.push(c.clone());
        out.push(c);
    }
    (out, roads)
}

pub struct UpdateArgs {
    pub prev: PathBuf,
    pub prev_world: Option<PathBuf>,
    pub world: PathBuf,
    pub changes: Option<PathBuf>,
    pub all: bool,
    pub areas: Vec<(f64, f64, f64, f64)>,
    pub all_blocks: bool,
    pub out: PathBuf,
    pub version: String,
    pub verify: bool,
    pub strict: bool,
    pub report: Option<PathBuf>,
    pub svg: Option<PathBuf>,
}

/// What differs between two tile entries: the bytes of the parts a client
/// fetches again (each part has its own SHA-256; the stream and the cache
/// fetch parts).
fn changed_part_bytes(old: Option<&TileEntry>, new: &TileEntry) -> u64 {
    let Some(old) = old else {
        return new.record.size + new.sections.size + new.ortho.map_or(0, |o| o.size);
    };
    let mut b = 0;
    if old.record.sha256 != new.record.sha256 {
        b += new.record.size;
    }
    if old.sections.sha256 != new.sections.sha256 {
        b += new.sections.size;
    }
    if let Some(o) = new.ortho
        && old.ortho.map(|x| x.sha256) != Some(o.sha256)
    {
        b += o.size;
    }
    b
}

/// The sections of a tile file's `SECT` part by tag.
fn tile_sections(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    use ocw_world::grid::files::{SECT_PART, read_tile_head, tile_part};
    let head = read_tile_head(bytes)?;
    let mut out = BTreeMap::new();
    let Some(s) = tile_part(bytes, &head, SECT_PART)? else {
        return Ok(out);
    };
    let n = u32::from_le_bytes(s.get(..4).ok_or("short")?.try_into().expect("4")) as usize;
    let mut at = 4;
    for _ in 0..n {
        let tag = String::from_utf8_lossy(s.get(at..at + 4).ok_or("short")?).into_owned();
        let len = u64::from_le_bytes(
            s.get(at + 4..at + 12)
                .ok_or("short")?
                .try_into()
                .expect("8"),
        ) as usize;
        let body = s.get(at + 12..at + 12 + len).ok_or("short")?;
        out.insert(tag, body.to_vec());
        at += 12 + len;
    }
    Ok(out)
}

/// What differs between two versions of a tile file: "record", "ortho"
/// and the tags of the sections that differ.
fn tile_diff(old: &[u8], new: &[u8]) -> Vec<String> {
    use ocw_world::grid::files::{ORTHO_PART, TILE_PART, read_tile_head};
    let (Ok(a), Ok(b)) = (read_tile_head(old), read_tile_head(new)) else {
        return vec!["head".into()];
    };
    let mut out = Vec::new();
    for (tag, label) in [(TILE_PART, "record"), (ORTHO_PART, "ortho")] {
        if a.part(tag).map(|p| p.sha256) != b.part(tag).map(|p| p.sha256) {
            out.push(label.to_string());
        }
    }
    let (sa, sb) = (
        tile_sections(old).unwrap_or_default(),
        tile_sections(new).unwrap_or_default(),
    );
    let tags: BTreeSet<&String> = sa.keys().chain(sb.keys()).collect();
    for t in tags {
        if sa.get(t) != sb.get(t) {
            out.push(t.clone());
        }
    }
    out
}

/// `world-builder grid-update`.
pub fn update(a: &UpdateArgs) -> Result<(), String> {
    let t0 = Instant::now();
    let pkg = read_pkg(&a.world)?;
    let old_graph: Option<RoadGraph> = match &a.prev_world {
        Some(w) => read_pkg(w)?.graph.map(|g| (*g).clone()),
        None => None,
    };
    let prev_index = GridIndex::parse(&read_text(&a.prev.join(INDEX_FILE))?)?;
    let frame = ocw_world::grid::cut::grid_frame(&pkg)?;
    let zone_label = frame.zone.label();
    let prev = prev_index
        .zone(&zone_label)
        .ok_or_else(|| format!("{}: no zone {zone_label}", a.prev.display()))?;
    let changes = match &a.changes {
        Some(p) => Changes::parse(&read_text(p)?)?,
        None => Changes::default(),
    };
    let t_read = t0.elapsed().as_secs_f64();
    // The rule.
    let t1 = Instant::now();
    let (shapes, road_shapes) = project_changes(&changes, &a.areas, &pkg);
    let tile_m = f64::from(pkg.tile_size_m);
    let dirty: Dirty = if a.all {
        everything(pkg.tiles.keys().copied())
    } else {
        let mut graphs: Vec<&RoadGraph> = Vec::new();
        if let Some(g) = &old_graph {
            graphs.push(g);
        }
        if let Some(g) = &pkg.graph {
            graphs.push(g);
        }
        dirty_tiles(
            &shapes,
            &road_shapes,
            &graphs,
            tile_m,
            &DirtyRule::default(),
        )
    };
    let dirty_keys: BTreeSet<TileKey> = dirty
        .tiles
        .keys()
        .copied()
        .filter(|k| pkg.tiles.contains_key(k))
        .collect();
    let dirty_tiles_g: BTreeSet<GridTile> = dirty_keys
        .iter()
        .filter_map(|&k| GridTile::of_key(&frame, k))
        .collect();
    let mut dirty_blocks: BTreeSet<GridBlock> = dirty_tiles_g.iter().map(GridTile::block).collect();
    // A graph block holds the whole road graph's vertex numbering and its
    // fingerprint (S-3a), so any change of the graph changes every block:
    // all of them are cut then (deviation of S-3d until W5 gives the
    // blocks stable ids). Since Q11 (a) a block holds no tile's details, so
    // a change of a tile's details alone no longer changes its block.
    let graph_changed = match (&old_graph, &pkg.graph) {
        (Some(a), Some(b)) => a.fingerprint() != b.fingerprint(),
        (None, None) => false,
        _ => true,
    };
    if a.all_blocks || graph_changed {
        dirty_blocks.extend(prev.blocks.iter().filter_map(|b| GridBlock::parse(&b.name)));
        for k in pkg.tiles.keys() {
            if let Some(t) = GridTile::of_key(&frame, *k) {
                dirty_blocks.insert(t.block());
            }
        }
    }
    let t_rule = t1.elapsed().as_secs_f64();
    // Cut what is dirty, keep the rest.
    let t2 = Instant::now();
    let (mut zone, mut files, kept) = grid_files_update(&pkg, prev, &dirty_tiles_g, &dirty_blocks)?;
    let t_cut = t2.elapsed().as_secs_f64();
    // The determinism check: a full cut of the same build.
    let t3 = Instant::now();
    let prev_tiles: BTreeMap<&str, &TileEntry> =
        prev.tiles.iter().map(|t| (t.name.as_str(), t)).collect();
    let prev_blocks: BTreeMap<&str, _> = prev.blocks.iter().map(|b| (b.name.as_str(), b)).collect();
    let mut misses: Vec<String> = Vec::new();
    let mut block_misses: Vec<String> = Vec::new();
    let mut changed: Vec<String> = Vec::new();
    let mut changed_blocks: Vec<String> = Vec::new();
    let mut verified = false;
    let mut changed_what: BTreeMap<String, usize> = BTreeMap::new();
    let mut missed_what: BTreeMap<String, usize> = BTreeMap::new();
    if a.verify {
        let (full, full_files) = grid_files(&pkg)?;
        let bytes_of: BTreeMap<&str, &Vec<u8>> =
            full_files.iter().map(|(p, b)| (p.as_str(), b)).collect();
        let mine: BTreeMap<String, usize> = zone
            .tiles
            .iter()
            .enumerate()
            .map(|(i, t)| (t.name.clone(), i))
            .collect();
        if full.tiles.len() != zone.tiles.len() || full.blocks.len() != zone.blocks.len() {
            return Err("the full cut has other tiles or blocks than the update".into());
        }
        for f in &full.tiles {
            let i = mine[&f.name];
            let missed = zone.tiles[i].sha256 != f.sha256;
            if let Some(p) = prev_tiles.get(f.name.as_str())
                && p.sha256 != f.sha256
            {
                // What changed in it (the parts and the sections by tag).
                if let Ok(old) = std::fs::read(a.prev.join(&p.path)) {
                    for what in tile_diff(&old, bytes_of[f.path.as_str()]) {
                        *changed_what.entry(what.clone()).or_insert(0) += 1;
                        if missed {
                            *missed_what.entry(what).or_insert(0) += 1;
                        }
                    }
                }
            }
            if prev_tiles.get(f.name.as_str()).map(|p| p.sha256) != Some(f.sha256) {
                changed.push(f.name.clone());
            }
            if missed {
                // A kept tile the full build changed: the rule missed it.
                misses.push(f.name.clone());
                zone.tiles[i] = f.clone();
                files.push((f.path.clone(), bytes_of[f.path.as_str()].clone()));
            }
        }
        let mine: BTreeMap<String, usize> = zone
            .blocks
            .iter()
            .enumerate()
            .map(|(i, b)| (b.name.clone(), i))
            .collect();
        for f in &full.blocks {
            let i = *mine
                .get(&f.name)
                .ok_or_else(|| format!("{}: not in the update", f.name))?;
            if prev_blocks.get(f.name.as_str()).map(|p| p.sha256) != Some(f.sha256) {
                changed_blocks.push(f.name.clone());
            }
            if zone.blocks[i].sha256 != f.sha256 {
                block_misses.push(f.name.clone());
                zone.blocks[i] = f.clone();
                files.push((f.path.clone(), bytes_of[f.path.as_str()].clone()));
            }
        }
        verified = true;
        if a.strict && (!misses.is_empty() || !block_misses.is_empty()) {
            return Err(format!(
                "the dirty-tile rule missed {} tile(s) and {} block(s) the full build changed: {}",
                misses.len(),
                block_misses.len(),
                misses
                    .iter()
                    .chain(&block_misses)
                    .take(12)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    } else {
        for t in &zone.tiles {
            if prev_tiles.get(t.name.as_str()).map(|p| p.sha256) != Some(t.sha256) {
                changed.push(t.name.clone());
            }
        }
        for b in &zone.blocks {
            if prev_blocks.get(b.name.as_str()).map(|p| p.sha256) != Some(b.sha256) {
                changed_blocks.push(b.name.clone());
            }
        }
    }
    let t_verify = t3.elapsed().as_secs_f64();
    // Write: the cut files, the kept ones, the index.
    let t4 = Instant::now();
    let replaced: BTreeSet<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
    for p in &kept {
        if !replaced.contains(p.as_str()) {
            keep(&a.prev.join(p), &a.out.join(p))?;
        }
    }
    let mut cut_bytes = 0u64;
    for (p, b) in &files {
        write(&a.out.join(p), b)?;
        cut_bytes += b.len() as u64;
    }
    zone.tiles.sort_by(|x, y| x.name.cmp(&y.name));
    let mut zones: Vec<ZoneEntry> = prev_index
        .zones
        .iter()
        .filter(|z| z.zone != zone_label)
        .cloned()
        .collect();
    // Other zones of the previous version stay as they are.
    for z in &zones {
        for p in z
            .tiles
            .iter()
            .map(|t| &t.path)
            .chain(z.blocks.iter().map(|b| &b.path))
        {
            keep(&a.prev.join(p), &a.out.join(p))?;
        }
    }
    zones.push(zone.clone());
    zones.sort_by(|x, y| x.zone.cmp(&y.zone));
    let index = GridIndex {
        format: INDEX_FORMAT,
        version: a.version.clone(),
        source: pkg.name.clone(),
        zones,
    };
    write(&a.out.join(INDEX_FILE), index.to_json().as_bytes())?;
    let t_write = t4.elapsed().as_secs_f64();
    // The numbers.
    let total = pkg.tiles.len();
    let changed_set: BTreeSet<&str> = changed.iter().map(String::as_str).collect();
    let dirty_names: BTreeSet<String> = dirty_tiles_g.iter().map(GridTile::name).collect();
    let changed_in_dirty = changed
        .iter()
        .filter(|c| dirty_names.contains(c.as_str()))
        .count();
    let by_name: BTreeMap<&str, &TileEntry> =
        zone.tiles.iter().map(|t| (t.name.as_str(), t)).collect();
    let (mut file_bytes, mut part_bytes) = (0u64, 0u64);
    for c in &changed {
        let t = by_name[c.as_str()];
        file_bytes += t.size;
        part_bytes += changed_part_bytes(prev_tiles.get(c.as_str()).copied(), t);
    }
    let block_bytes: u64 = zone
        .blocks
        .iter()
        .filter(|b| changed_blocks.contains(&b.name))
        .map(|b| b.size)
        .sum();
    let count = |r: DirtyReason| {
        dirty_keys
            .iter()
            .filter(|k| dirty.tiles.get(k) == Some(&r))
            .count()
    };
    let pct = |n: usize| 100.0 * n as f64 / total.max(1) as f64;
    let l1: BTreeSet<String> = dirty_l1(&dirty_tiles_g).iter().map(|n| n.name()).collect();
    println!(
        "grid-update {} from {}: {} changed objects; {} of {} tiles dirty ({:.1} %: {} near a change, {} on {} touched roads ({:.0} km), {} near their junctions), {} graph blocks of {} cut{}; {} tiles changed ({} of them dirty), {} blocks changed{}",
        a.version,
        prev_index.version,
        changes.objects.len(),
        dirty_keys.len(),
        total,
        pct(dirty_keys.len()),
        count(DirtyReason::Near),
        count(DirtyReason::Road),
        dirty.roads,
        dirty.road_km,
        count(DirtyReason::Junction),
        dirty_blocks.len(),
        zone.blocks.len(),
        if graph_changed {
            " (the road graph changed: all)"
        } else {
            ""
        },
        changed.len(),
        changed_in_dirty,
        changed_blocks.len(),
        if verified {
            format!(
                "; verified against a full cut: {} tile(s) and {} block(s) the rule missed{}",
                misses.len(),
                block_misses.len(),
                if misses.is_empty() && block_misses.is_empty() {
                    String::new()
                } else {
                    " (taken from the full build)".into()
                }
            )
        } else {
            String::new()
        }
    );
    println!(
        "  a rider fetches {:.2} MB of tile parts ({:.2} MB of whole tile files) and {:.2} MB of graph blocks; {:.1} MB cut and written, {} files kept; read {:.1} s, rule {:.2} s, cut {:.1} s, verify {:.1} s, write {:.1} s",
        part_bytes as f64 / 1e6,
        file_bytes as f64 / 1e6,
        block_bytes as f64 / 1e6,
        cut_bytes as f64 / 1e6,
        kept.len(),
        t_read,
        t_rule,
        t_cut,
        t_verify,
        t_write
    );
    if !changed_what.is_empty() {
        let list = |m: &BTreeMap<String, usize>| {
            m.iter()
                .map(|(k, v)| format!("{k} {v}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        println!(
            "  what changed in the changed tiles: {}",
            list(&changed_what)
        );
        if !missed_what.is_empty() {
            println!("  … in the missed ones: {}", list(&missed_what));
        }
    }
    if let Some(p) = &a.report {
        let r = json!({
            "version": a.version,
            "prev": prev_index.version,
            "changes": {
                "source": changes.source,
                "ids": changes.ids.len(),
                "nodes": changes.ids.nodes.len(),
                "ways": changes.ids.ways.len(),
                "relations": changes.ids.relations.len(),
                "created": changes.ids.created,
                "modified": changes.ids.modified,
                "deleted": changes.ids.deleted,
                "objects": changes.objects.len(),
                "unseen": changes.unseen,
            },
            "tiles": total,
            "dirty": dirty_keys.len(),
            "dirty_pct": pct(dirty_keys.len()),
            "dirty_near": count(DirtyReason::Near),
            "dirty_road": count(DirtyReason::Road),
            "dirty_junction": count(DirtyReason::Junction),
            "dirty_all": count(DirtyReason::All),
            "roads_touched": dirty.roads,
            "road_km": dirty.road_km,
            "blocks": zone.blocks.len(),
            "blocks_cut": dirty_blocks.len(),
            "graph_changed": graph_changed,
            "changed": changed.len(),
            "changed_in_dirty": changed_in_dirty,
            "changed_blocks": changed_blocks.len(),
            "verified": verified,
            "misses": misses,
            "changed_what": changed_what,
            "missed_what": missed_what,
            "block_misses": block_misses,
            "bytes_tile_parts": part_bytes,
            "bytes_tile_files": file_bytes,
            "bytes_blocks": block_bytes,
            "bytes_cut": cut_bytes,
            "seconds": {
                "read": t_read, "rule": t_rule, "cut": t_cut, "verify": t_verify, "write": t_write,
                "all": t0.elapsed().as_secs_f64(),
            },
            "dirty_tiles": dirty_names,
            "dirty_l1": l1,
            "changed_tiles": changed_set,
        });
        write(
            p,
            serde_json::to_string_pretty(&r).expect("json").as_bytes(),
        )?;
    }
    if let Some(p) = &a.svg {
        let pic = svg(
            &pkg,
            &dirty,
            &dirty_keys,
            &changed_set,
            &misses,
            &shapes,
            &a.version,
            &prev_index.version,
            changes.objects.len(),
        );
        write(p, pic.as_bytes())?;
    }
    Ok(())
}

/// The L1 tiles over `tiles`: those holding a dirty tile, and the ones
/// whose ground raster's margin (two far cells beyond the square) reaches
/// one.
pub fn dirty_l1(tiles: &BTreeSet<GridTile>) -> BTreeSet<ocw_world::lod::LodName> {
    use ocw_world::lod::{Level, LodName};
    const MARGIN_M: f64 = 200.0;
    let mut out = BTreeSet::new();
    for t in tiles {
        let (e, n) = (f64::from(t.e_km) * 1000.0, f64::from(t.n_km) * 1000.0);
        for (de, dn) in [
            (-MARGIN_M, -MARGIN_M),
            (1000.0 + MARGIN_M, -MARGIN_M),
            (-MARGIN_M, 1000.0 + MARGIN_M),
            (1000.0 + MARGIN_M, 1000.0 + MARGIN_M),
            (500.0, 500.0),
        ] {
            out.insert(LodName::containing(Level::L1, t.zone, e + de, n + dn));
        }
    }
    out
}

/// A map of the dirty tiles (SVG): the package's tiles, the dirty ones by
/// their reason, the ones whose hash changed outlined, misses in red, the
/// roads and the changes.
#[allow(clippy::too_many_arguments)]
fn svg(
    pkg: &WorldPackage,
    dirty: &Dirty,
    dirty_keys: &BTreeSet<TileKey>,
    changed: &BTreeSet<&str>,
    misses: &[String],
    shapes: &[Change],
    version: &str,
    prev: &str,
    objects: usize,
) -> String {
    use std::fmt::Write;
    let frame = ocw_world::grid::cut::grid_frame(pkg).expect("on the grid");
    let keys: Vec<TileKey> = pkg.tiles.keys().copied().collect();
    let (x0, x1) = (
        keys.iter().map(|k| k.x).min().unwrap_or(0),
        keys.iter().map(|k| k.x).max().unwrap_or(0) + 1,
    );
    let (z0, z1) = (
        keys.iter().map(|k| k.z).min().unwrap_or(0),
        keys.iter().map(|k| k.z).max().unwrap_or(0) + 1,
    );
    let px = 18.0;
    let (w, h) = (f64::from(x1 - x0) * px, f64::from(z1 - z0) * px);
    let top = 84.0;
    let page_w = w.max(560.0);
    let legend_h = 6.0 * 20.0 + 16.0;
    let x = |m: f64| (m / 1000.0 - f64::from(x0)) * px;
    let y = |m: f64| (m / 1000.0 - f64::from(z0)) * px + top;
    let mut s = String::new();
    let _ = write!(
        s,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{:.0}" height="{:.0}" font-family="sans-serif" font-size="13">
<rect width="100%" height="100%" fill="#fafaf7"/>
<defs><clipPath id="map"><rect x="0" y="{top}" width="{w:.0}" height="{h:.0}"/></clipPath></defs>
"##,
        page_w,
        h + top + legend_h
    );
    let total = keys.len();
    let _ = writeln!(
        s,
        r##"<text x="8" y="20" font-size="16" font-weight="bold">Incremental world build: {version} from {prev}</text>
<text x="8" y="44">{objects} changed OSM objects; {} of {total} tiles dirty ({:.1} %), {} changed;</text>
<text x="8" y="64">{} through-roads touched ({:.0} km)</text>"##,
        dirty_keys.len(),
        100.0 * dirty_keys.len() as f64 / total.max(1) as f64,
        changed.len(),
        dirty.roads,
        dirty.road_km
    );
    let miss: BTreeSet<&str> = misses.iter().map(String::as_str).collect();
    for k in &keys {
        let name = GridTile::of_key(&frame, *k)
            .map(|t| t.name())
            .unwrap_or_default();
        let fill = match dirty_keys.contains(k).then(|| dirty.tiles[k]) {
            _ if miss.contains(name.as_str()) => "#d62728",
            Some(DirtyReason::Near) => "#f6c27a",
            Some(DirtyReason::Road) => "#8fb8e0",
            Some(DirtyReason::Junction) => "#c3a6dd",
            Some(DirtyReason::All) => "#999999",
            None => "#ecece6",
        };
        let o = k.origin(1000.0);
        let stroke = if changed.contains(name.as_str()) {
            r##" stroke="#222" stroke-width="1.6""##
        } else {
            r##" stroke="#fafaf7" stroke-width="0.6""##
        };
        let _ = writeln!(
            s,
            r##"<rect x="{:.1}" y="{:.1}" width="{px}" height="{px}" fill="{fill}"{stroke}/>"##,
            x(o[0]),
            y(o[1])
        );
    }
    if let Some(g) = &pkg.graph {
        let _ = write!(
            s,
            r##"<g fill="none" stroke="#6b6b66" stroke-linecap="round" clip-path="url(#map)">"##
        );
        for e in &g.edges {
            use ocw_world::graph::RoadClass as C;
            let wdt = match e.class {
                C::Trunk | C::Primary | C::Secondary => 1.1,
                C::Tertiary | C::Unclassified => 0.6,
                _ => continue,
            };
            let mut d = String::new();
            for (i, p) in e.points.iter().enumerate() {
                let _ = write!(
                    d,
                    "{}{:.1},{:.1}",
                    if i == 0 { "M" } else { " L" },
                    x(p[0]),
                    y(p[1])
                );
            }
            let _ = writeln!(s, r##"<path d="{d}" stroke-width="{wdt}"/>"##);
        }
        let _ = writeln!(s, "</g>");
    }
    let _ = write!(
        s,
        r##"<g fill="#111" stroke="#111" stroke-width="0.8" clip-path="url(#map)">"##
    );
    for c in shapes {
        match c {
            Change::Line(l) if l.len() == 1 => {
                let _ = writeln!(
                    s,
                    r##"<circle cx="{:.1}" cy="{:.1}" r="1.2"/>"##,
                    x(l[0][0]),
                    y(l[0][1])
                );
            }
            Change::Line(l) | Change::Area(l) => {
                let mut d = String::new();
                for (i, p) in l.iter().enumerate() {
                    let _ = write!(
                        d,
                        "{}{:.1},{:.1}",
                        if i == 0 { "M" } else { " L" },
                        x(p[0]),
                        y(p[1])
                    );
                }
                let _ = writeln!(s, r##"<path d="{d}" fill="none"/>"##);
            }
        }
    }
    let _ = writeln!(s, "</g>");
    let mut ly = h + top + 24.0;
    for (c, label) in [
        ("#f6c27a", "dirty: within 1 km of a change"),
        ("#8fb8e0", "dirty: on a touched through-road"),
        ("#c3a6dd", "dirty: 200 m around its junctions"),
        ("#ecece6", "kept (not rebuilt)"),
        ("#d62728", "changed but missed by the rule"),
    ] {
        let _ = writeln!(
            s,
            r##"<rect x="8" y="{:.0}" width="14" height="14" fill="{c}" stroke="#999" stroke-width="0.4"/><text x="28" y="{ly:.0}">{label}</text>"##,
            ly - 11.0,
        );
        ly += 20.0;
    }
    let _ = writeln!(
        s,
        r##"<rect x="8" y="{:.0}" width="14" height="14" fill="none" stroke="#222" stroke-width="1.6"/><text x="28" y="{ly:.0}">tile file changed; black marks: changed OSM objects</text>"##,
        ly - 11.0
    );
    s.push_str("</svg>\n");
    s
}

/// Two versions compared file by file (tiles, graph blocks, far-view
/// tiles; manifests when both are signed): the counts and the bytes a
/// rider on `a` downloads to ride `b`.
pub fn compare(
    a: &Path,
    b: &Path,
    json_out: Option<&Path>,
    expect_same: bool,
) -> Result<(), String> {
    let grid = |d: &Path| -> Result<Option<GridIndex>, String> {
        let p = d.join(INDEX_FILE);
        if !p.is_file() {
            return Ok(None);
        }
        GridIndex::parse(&read_text(&p)?).map(Some)
    };
    let lod = |d: &Path| -> Result<Option<LodIndex>, String> {
        let p = d.join(LOD_INDEX_FILE);
        if !p.is_file() {
            return Ok(None);
        }
        LodIndex::from_json(&read_text(&p)?).map(Some)
    };
    // name -> (sha256, size) per kind.
    type Files = BTreeMap<String, (String, u64)>;
    // The tiles' parts a rider fetches (spec 4.7.4 Q11 (a)): the stream
    // part – the record with the tile's details – (before Q11 the record
    // and the sections, the same bytes), and the orthophoto (the desktop).
    let parts = |g: &Option<GridIndex>| -> Files {
        let mut out = Files::new();
        if let Some(g) = g {
            for z in &g.zones {
                for t in &z.tiles {
                    match t.stream {
                        Some(p) => {
                            out.insert(
                                format!("{} stream", t.name),
                                (p.sha256.to_string(), p.size),
                            );
                        }
                        None => {
                            for (k, p) in [("record", t.record), ("sections", t.sections)] {
                                out.insert(
                                    format!("{} {k}", t.name),
                                    (p.sha256.to_string(), p.size),
                                );
                            }
                        }
                    }
                    if let Some(o) = t.ortho {
                        out.insert(format!("{} ortho", t.name), (o.sha256.to_string(), o.size));
                    }
                }
            }
        }
        out
    };
    let lists = |g: &Option<GridIndex>, l: &Option<LodIndex>| -> [Files; 3] {
        let mut out: [Files; 3] = Default::default();
        if let Some(g) = g {
            for z in &g.zones {
                for t in &z.tiles {
                    out[0].insert(t.name.clone(), (t.sha256.to_string(), t.size));
                }
                for bl in &z.blocks {
                    out[1].insert(bl.name.clone(), (bl.sha256.to_string(), bl.size));
                }
            }
        }
        if let Some(l) = l {
            for t in &l.tiles {
                out[2].insert(t.name.clone(), (t.sha256.to_string(), t.size));
            }
        }
        out
    };
    let (ga, gb, la, lb) = (grid(a)?, grid(b)?, lod(a)?, lod(b)?);
    if ga.is_none() && la.is_none() {
        return Err(format!(
            "{}: no {INDEX_FILE} or {LOD_INDEX_FILE}",
            a.display()
        ));
    }
    let (fa, fb) = (lists(&ga, &la), lists(&gb, &lb));
    let have: BTreeSet<&str> = fa
        .iter()
        .flat_map(|m| m.values().map(|v| v.0.as_str()))
        .collect();
    let mut report = serde_json::Map::new();
    let mut differ = 0usize;
    let mut download = 0u64;
    for (i, kind) in ["tiles", "blocks", "lod"].iter().enumerate() {
        let (x, y) = (&fa[i], &fb[i]);
        let same = y.iter().filter(|(k, v)| x.get(*k) == Some(v)).count();
        let changed: Vec<&String> = y
            .iter()
            .filter(|(k, v)| x.get(*k).is_some_and(|o| o != *v))
            .map(|(k, _)| k)
            .collect();
        let added = y.keys().filter(|k| !x.contains_key(*k)).count();
        let removed = x.keys().filter(|k| !y.contains_key(*k)).count();
        let new_bytes: u64 = y
            .values()
            .filter(|v| !have.contains(v.0.as_str()))
            .map(|v| v.1)
            .sum();
        download += new_bytes;
        differ += changed.len() + added + removed;
        println!(
            "  {kind}: {} in {}, {} in {}: {same} same, {} changed, {added} new, {removed} gone; {:.2} MB to fetch",
            x.len(),
            a.display(),
            y.len(),
            b.display(),
            changed.len(),
            new_bytes as f64 / 1e6
        );
        if !changed.is_empty() && changed.len() <= 8 {
            println!(
                "    changed: {}",
                changed
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        report.insert(
            (*kind).into(),
            json!({"a": x.len(), "b": y.len(), "same": same, "changed": changed.len(),
                   "added": added, "removed": removed, "bytes": new_bytes}),
        );
    }
    // The signed versions' manifests and root.
    let manifests = |d: &Path| -> BTreeMap<String, u64> {
        std::fs::read_dir(d.join("manifests"))
            .map(|r| {
                r.flatten()
                    .filter_map(|e| {
                        let m = e.metadata().ok()?;
                        Some((e.file_name().to_string_lossy().into_owned(), m.len()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let (ma, mb) = (manifests(a), manifests(b));
    if !mb.is_empty() {
        let new: u64 = mb
            .iter()
            .filter(|(k, _)| !ma.contains_key(*k))
            .map(|(_, v)| v)
            .sum();
        let root = std::fs::metadata(b.join("root.json")).map_or(0, |m| m.len());
        let n_new = mb.keys().filter(|k| !ma.contains_key(*k)).count();
        println!(
            "  manifests: {} of {} new ({:.1} kB), root.json {:.1} kB",
            n_new,
            mb.len(),
            new as f64 / 1e3,
            root as f64 / 1e3
        );
        download += new + root;
        report.insert(
            "manifests".into(),
            json!({"count": mb.len(), "new": n_new, "bytes": new, "root": root}),
        );
    }
    // What the stream fetches of the tiles: their parts, not whole files.
    let (pa, pb) = (parts(&ga), parts(&gb));
    let have_parts: BTreeSet<&str> = pa.values().map(|v| v.0.as_str()).collect();
    let part_bytes = |ortho: bool| -> u64 {
        pb.iter()
            .filter(|(k, v)| k.ends_with(" ortho") == ortho && !have_parts.contains(v.0.as_str()))
            .map(|(_, v)| v.1)
            .sum()
    };
    let (stream_bytes, ortho_bytes) = (part_bytes(false), part_bytes(true));
    let whole_tiles = report["tiles"]["bytes"].as_u64().unwrap_or(0);
    let parts_download = download - whole_tiles + stream_bytes + ortho_bytes;
    println!(
        "  tile parts a rider fetches: {:.2} MB (record and details) + {:.2} MB of orthophotos (the desktop)",
        stream_bytes as f64 / 1e6,
        ortho_bytes as f64 / 1e6
    );
    report.insert(
        "tile_parts".into(),
        json!({"stream_bytes": stream_bytes, "ortho_bytes": ortho_bytes}),
    );
    println!(
        "{} -> {}: {} file(s) differ; a rider on the first fetches {:.2} MB to ride the second ({:.2} MB of whole files)",
        a.display(),
        b.display(),
        differ,
        parts_download as f64 / 1e6,
        download as f64 / 1e6
    );
    report.insert("differ".into(), json!(differ));
    report.insert("download_bytes".into(), json!(parts_download));
    report.insert("download_whole_files_bytes".into(), json!(download));
    if let Some(p) = json_out {
        write(
            p,
            serde_json::to_string_pretty(&serde_json::Value::Object(report))
                .expect("json")
                .as_bytes(),
        )?;
    }
    if expect_same && differ > 0 {
        return Err(format!("{differ} file(s) differ"));
    }
    Ok(())
}

/// `world-builder grid-first-ride` (spec 4.7.4 Q11): what a rider's first
/// ride on the version in `dir` downloads near a point.
pub fn first_ride(
    dir: &Path,
    at: Option<&str>,
    radius: i32,
    block_reach_km: f64,
    zone: Option<&str>,
    json_out: Option<&Path>,
) -> Result<(), String> {
    let index = GridIndex::parse(&read_text(&dir.join(INDEX_FILE))?)?;
    let z = match zone {
        Some(l) => index.zone(l).ok_or_else(|| format!("no zone {l}"))?,
        None => index.zones.first().ok_or("no zones")?,
    };
    let tiles: Vec<(GridTile, &TileEntry)> = z
        .tiles
        .iter()
        .filter_map(|t| Some((GridTile::parse(&t.name)?, t)))
        .collect();
    if tiles.is_empty() {
        return Err("the zone has no tiles".into());
    }
    // The point (km of the zone): given, or the block corner nearest the
    // middle of the zone's tiles.
    let (e, n) = match at {
        Some(s) => {
            let (a, b) = s.split_once(',').ok_or("--at E_KM,N_KM")?;
            (
                a.trim().parse::<f64>().map_err(|e| e.to_string())?,
                b.trim().parse::<f64>().map_err(|e| e.to_string())?,
            )
        }
        None => {
            let k = tiles.len() as f64;
            let me = tiles
                .iter()
                .map(|(t, _)| f64::from(t.e_km) + 0.5)
                .sum::<f64>()
                / k;
            let mn = tiles
                .iter()
                .map(|(t, _)| f64::from(t.n_km) + 0.5)
                .sum::<f64>()
                / k;
            let b = ocw_world::grid::BLOCK_TILES as f64;
            ((me / b).round() * b, (mn / b).round() * b)
        }
    };
    let te = e.floor() as i32;
    let tn = n.floor() as i32;
    let stream_size = |t: &TileEntry| t.stream.map_or(t.record.size + t.sections.size, |p| p.size);
    let near: Vec<&TileEntry> = tiles
        .iter()
        .filter(|(t, _)| (t.e_km - te).abs().max((t.n_km - tn).abs()) <= radius)
        .map(|(_, t)| *t)
        .collect();
    let tile_bytes: u64 = near.iter().map(|t| stream_size(t)).sum();
    let ortho_bytes: u64 = near.iter().filter_map(|t| t.ortho).map(|o| o.size).sum();
    let b_m = ocw_world::grid::BLOCK_TILES as f64;
    let reach: Vec<&BlockEntry> = z
        .blocks
        .iter()
        .filter(|b| {
            GridBlock::parse(&b.name).is_some_and(|g| {
                let (e0, n0) = (f64::from(g.e_km), f64::from(g.n_km));
                let de = (e0 - e).max(e - (e0 + b_m)).max(0.0);
                let dn = (n0 - n).max(n - (n0 + b_m)).max(0.0);
                de.hypot(dn) <= block_reach_km
            })
        })
        .collect();
    let reach_bytes: u64 = reach.iter().map(|b| b.size).sum();
    let all_bytes: u64 = z.blocks.iter().map(|b| b.size).sum();
    let details = z.tiles.iter().all(|t| t.stream.is_some());
    println!(
        "{} zone {} ({}): a first ride at {e:.1} / {n:.1} km",
        dir.display(),
        z.zone,
        if details {
            "tiles carry their details, Q11 (a)"
        } else {
            "blocks carry the tiles' details, before Q11"
        }
    );
    for b in &reach {
        // Its largest sections (what a block holds since Q11: the network).
        let mut top = std::fs::read(dir.join(&b.path))
            .ok()
            .and_then(|bytes| {
                let len = usize::from(u16::from_le_bytes(bytes.get(8..10)?.try_into().ok()?));
                Some(ocw_world::package::section_sizes(bytes.get(10 + len..)?))
            })
            .unwrap_or_default();
        top.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let top: Vec<String> = top
            .iter()
            .take(6)
            .map(|(t, n)| format!("{} {:.2}", String::from_utf8_lossy(t), *n as f64 / 1e6))
            .collect();
        println!(
            "  block {} {:.2} MB (largest sections, MB: {})",
            b.name,
            b.size as f64 / 1e6,
            top.join(", ")
        );
    }
    println!(
        "  {} blocks within {block_reach_km} km: {:.2} MB; all {} blocks of the zone (what the apps fetch at the start): {:.2} MB",
        reach.len(),
        reach_bytes as f64 / 1e6,
        z.blocks.len(),
        all_bytes as f64 / 1e6
    );
    println!(
        "  {} tiles within ring {radius}: {:.2} MB streamed (record and details) + {:.2} MB orthophotos (the desktop)",
        near.len(),
        tile_bytes as f64 / 1e6,
        ortho_bytes as f64 / 1e6
    );
    println!(
        "  first ride: {:.2} MB with the blocks near the point, {:.2} MB with all the zone's blocks",
        (reach_bytes + tile_bytes) as f64 / 1e6,
        (all_bytes + tile_bytes) as f64 / 1e6
    );
    if let Some(p) = json_out {
        let r = json!({
            "zone": z.zone, "at_km": [e, n], "details_in_tiles": details,
            "blocks_near": reach.iter().map(|b| json!({"name": b.name, "bytes": b.size})).collect::<Vec<_>>(),
            "blocks_near_bytes": reach_bytes, "blocks_all": z.blocks.len(), "blocks_all_bytes": all_bytes,
            "tiles": near.len(), "tile_bytes": tile_bytes, "ortho_bytes": ortho_bytes,
        });
        write(
            p,
            serde_json::to_string_pretty(&r).expect("json").as_bytes(),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::geo::UtmZone;

    #[test]
    fn dirty_l1_takes_the_squares_whose_margin_reaches_the_tile() {
        let z = UtmZone::parse("32N").unwrap();
        // A tile inside its L1 square: that square only.
        let t = GridTile {
            zone: z,
            e_km: 457,
            n_km: 5425,
        };
        let l = dirty_l1(&BTreeSet::from([t]));
        assert_eq!(l.len(), 1);
        assert_eq!(l.iter().next().unwrap().name(), "L1/32N/456/5424");
        // A tile at a square's corner: the four squares around.
        let t = GridTile {
            zone: z,
            e_km: 459,
            n_km: 5427,
        };
        let l: Vec<String> = dirty_l1(&BTreeSet::from([t]))
            .iter()
            .map(|n| n.name())
            .collect();
        assert_eq!(
            l,
            [
                "L1/32N/456/5424",
                "L1/32N/456/5428",
                "L1/32N/460/5424",
                "L1/32N/460/5428"
            ]
        );
    }
}
