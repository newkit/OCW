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

/// A zone built in pieces (spec 4.7.3 Q7 (C)): the region's roads file
/// and its pieces with their boxes (south, west, north, east).
pub struct Pieced<'a> {
    pub roads: &'a Path,
    pub pieces: &'a [PieceArg],
    pub name: Option<String>,
}

/// A piece and its box (south, west, north, east).
pub type PieceArg = (PathBuf, (f64, f64, f64, f64));

/// `PIECE.ocwpkg=S,W,N,E`.
pub fn parse_piece(s: &str) -> Result<PieceArg, String> {
    let (path, b) = s
        .rsplit_once('=')
        .ok_or("expected PIECE.ocwpkg=south,west,north,east")?;
    let v: Vec<f64> = b
        .split(',')
        .map(|p| p.trim().parse::<f64>().map_err(|e| format!("{p}: {e}")))
        .collect::<Result<_, _>>()?;
    match v[..] {
        [s, w, n, e] if s < n && w < e => Ok((PathBuf::from(path), (s, w, n, e))),
        _ => Err("expected south,west,north,east with south < north and west < east".into()),
    }
}

/// Writes `files` under `out`; returns their bytes.
fn write_files(out: &Path, files: &[(String, Vec<u8>)]) -> Result<u64, String> {
    let mut n = 0;
    for (path, bytes) in files {
        let p = out.join(path);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        std::fs::write(&p, bytes).map_err(|e| format!("{}: {e}", p.display()))?;
        n += bytes.len() as u64;
    }
    Ok(n)
}

/// The zone of a region built in pieces, one piece in memory at a time.
fn pieced_zone(p: &Pieced, out: &Path) -> Result<(ZoneEntry, String, usize, u64), String> {
    use ocw_world::grid::pieces::PieceGrid;
    let t0 = std::time::Instant::now();
    let roads = crate::roads_cmd::read_package(p.roads)?;
    let proj = roads.projection();
    let size = f64::from(roads.tile_size_m);
    let mut grid =
        PieceGrid::new(roads, p.name.clone()).map_err(|e| format!("{}: {e}", p.roads.display()))?;
    let (mut n_files, mut n_bytes) = (0usize, 0u64);
    for (path, b) in p.pieces {
        let pkg = read(path)?;
        let own = |k| crate::roads_cmd::own_tile(&proj, *b, k, size);
        let (files, r) = grid
            .add_piece(&pkg, &own)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        n_bytes += write_files(out, &files)?;
        n_files += files.len();
        println!(
            "piece {}: {} of its {} tiles its own; owns {} places, {} landmarks, {} bus stops, {} car parks, {} road edges",
            path.display(),
            r.own_tiles,
            r.tiles,
            r.places,
            r.landmarks,
            r.stops,
            r.parking,
            r.edges
        );
    }
    let [rules, controls, tunnels, minis] = grid.unowned();
    if rules + controls + tunnels + minis > 0 {
        println!(
            "  owned by no piece (taken from the first piece that has them): {rules} traffic rules, {controls} signal lists, {tunnels} tunnel sections, {minis} mini-roundabouts"
        );
    }
    let (zone, blocks) = grid
        .finish()
        .map_err(|e| format!("{}: {e}", p.roads.display()))?;
    n_bytes += write_files(out, &blocks)?;
    n_files += blocks.len();
    println!(
        "{} + {} pieces: zone {}, {} tiles, {} graph blocks, cut in {:.1} s",
        p.roads.display(),
        p.pieces.len(),
        zone.zone,
        zone.tiles.len(),
        zone.blocks.len(),
        t0.elapsed().as_secs_f64()
    );
    print_blocks(&zone);
    let name = zone.name.clone();
    Ok((zone, name, n_files, n_bytes))
}

/// Writes the grid files of `worlds` (one UTM package per zone) and of a
/// zone built in pieces into `out`.
pub fn run(
    worlds: &[PathBuf],
    pieced: Option<Pieced>,
    out: &Path,
    version: &str,
) -> Result<(), String> {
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
        n_bytes += write_files(out, &files)?;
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
    if let Some(p) = pieced {
        let (zone, name, n, b) = pieced_zone(&p, out)?;
        if zones.iter().any(|z| z.zone == zone.zone) {
            return Err(format!(
                "{}: a second package of zone {} (one package per zone for now)",
                p.roads.display(),
                zone.zone
            ));
        }
        n_files += n;
        n_bytes += b;
        sources.push(name);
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

/// `world-builder grid-root` (spec 4.7.4 S-3c): the signed root and block
/// manifests of the version in `dir` from its `grid.json` and / or
/// `lod.json`.
pub fn root(
    dir: &Path,
    key: Option<&ocw_world::manifest::SigningKeyPair>,
    version: Option<&str>,
    latest: bool,
) -> Result<(), String> {
    use ocw_world::grid::root;
    use ocw_world::lod::index::{LOD_INDEX_FILE, LodIndex};
    let t0 = std::time::Instant::now();
    let text = |name: &str| -> Result<Option<String>, String> {
        let p = dir.join(name);
        if !p.is_file() {
            return Ok(None);
        }
        std::fs::read_to_string(&p)
            .map(Some)
            .map_err(|e| format!("{}: {e}", p.display()))
    };
    let grid = text(INDEX_FILE)?
        .map(|t| GridIndex::parse(&t))
        .transpose()?;
    let lod = text(LOD_INDEX_FILE)?
        .map(|t| LodIndex::from_json(&t))
        .transpose()?;
    if grid.is_none() && lod.is_none() {
        return Err(format!(
            "{}: neither {INDEX_FILE} nor {LOD_INDEX_FILE}",
            dir.display()
        ));
    }
    let dir_name = dir
        .canonicalize()
        .ok()
        .and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let version = version.map_or(dir_name, str::to_string);
    let created = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    // The route list of every zone, from its graph blocks (spec 4.7.4
    // *The route list in the root*): what the apps list before any block.
    let mut grid = grid;
    let mut names = Vec::new();
    if let Some(g) = grid.as_mut() {
        for z in &mut g.zones {
            names.extend(fill_routes(dir, z)?);
        }
    }
    let mut built = root::build(grid.as_ref(), lod.as_ref(), &version, created)?;
    built.add_names(&names);
    let blocks_bytes: u64 = grid
        .iter()
        .flat_map(|g| &g.zones)
        .flat_map(|z| &z.blocks)
        .map(|b| b.size)
        .sum();
    let name_files: Vec<(String, Vec<u8>)> = built
        .files
        .iter()
        .filter(|(p, _)| p.starts_with(ocw_world::grid::names::NAMES_DIR))
        .cloned()
        .collect();
    report_names(&name_files, blocks_bytes);
    let mut bytes = 0u64;
    for (path, b) in &built.files {
        let p = dir.join(path);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        std::fs::write(&p, b).map_err(|e| format!("{}: {e}", p.display()))?;
        bytes += b.len() as u64;
    }
    let json = match key {
        Some(k) => root::to_signed_json(&built.root, k),
        None => {
            eprintln!(
                "warning: no --key: root.json is unsigned (loads only with the unsigned switch)"
            );
            root::to_unsigned_json(&built.root)
        }
    };
    let p = dir.join(root::ROOT_FILE);
    std::fs::write(&p, &json).map_err(|e| format!("{}: {e}", p.display()))?;
    let r = &built.root;
    let (tiles, blocks, lods, listed) = r.manifests.iter().fold((0, 0, 0, 0u64), |a, m| {
        (a.0 + m.tiles, a.1 + m.blocks, a.2 + m.lod, a.3 + m.bytes)
    });
    let largest = r.manifests.iter().map(|m| m.size).max().unwrap_or(0);
    println!(
        "version {version}: {} block manifests ({:.1} kB, largest {:.1} kB) for {tiles} tiles, {blocks} graph blocks and {lods} far-view tiles ({:.1} MB listed); root.json {:.1} kB, {}; {:.0} ms",
        r.manifests.len(),
        bytes as f64 / 1e3,
        largest as f64 / 1e3,
        listed as f64 / 1e6,
        json.len() as f64 / 1e3,
        if key.is_some() { "signed" } else { "UNSIGNED" },
        t0.elapsed().as_secs_f64() * 1000.0
    );
    if latest {
        let parent = dir
            .canonicalize()
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .parent()
            .ok_or("the version's folder has no parent")?
            .to_path_buf();
        let l = parent.join(root::LATEST_FILE);
        std::fs::write(&l, format!("{version}\n")).map_err(|e| format!("{}: {e}", l.display()))?;
        println!("{} → {version}", l.display());
    }
    Ok(())
}

/// The graph blocks of `zone` from the version's folder `dir`, each
/// checked against its SHA-256 in the index.
pub fn read_blocks(dir: &Path, zone: &ZoneEntry) -> Result<Vec<Vec<u8>>, String> {
    zone.blocks
        .iter()
        .map(|b| {
            let p = dir.join(&b.path);
            let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            if ocw_world::manifest::sha256(&bytes) != b.sha256 {
                return Err(format!(
                    "{}: does not match its SHA-256 in the index",
                    p.display()
                ));
            }
            Ok(bytes)
        })
        .collect()
}

/// Lists the routes of `zone`'s graph blocks in its entry (spec 4.7.4
/// *The route list in the root*), from the blocks in `dir`, and returns
/// the zone's name index (spec 4.7.5 E4: its place and road names per
/// 64 km square and level) from the same joined blocks.
fn fill_routes(
    dir: &Path,
    zone: &mut ZoneEntry,
) -> Result<Vec<ocw_world::grid::names::NameIndex>, String> {
    if zone.blocks.is_empty() {
        return Ok(Vec::new());
    }
    let blocks = read_blocks(dir, zone)?;
    let a = ocw_world::grid::assemble::assemble(zone, &blocks)
        .map_err(|e| format!("zone {}: {e}", zone.zone))?;
    drop(blocks);
    let frame = zone.frame()?;
    let base = a.package.base();
    let (list, skipped) = match base.graph.as_deref() {
        Some(g) => ocw_world::grid::routes::zone_routes(&base.routes, g, &frame, zone.block_km()),
        None => (Vec::new(), Vec::new()),
    };
    for s in &skipped {
        eprintln!(
            "warning: zone {}: route left out of the list: {s}",
            zone.zone
        );
    }
    let names = ocw_world::grid::names::build(&frame, base.graph.as_deref(), base.places.as_ref());
    println!(
        "zone {} ({}): {} route(s) listed in the root{}; name index: {} file(s), {} places, {} roads",
        zone.zone,
        ocw_world::grid::world_id(&ocw_world::grid::GridWorldName {
            zone: &zone.zone,
            name: &zone.name,
            version: "",
            root_sha256: None,
        }),
        list.len(),
        if skipped.is_empty() {
            String::new()
        } else {
            format!(", {} left out", skipped.len())
        },
        names.len(),
        names.iter().map(|f| f.places.len()).sum::<usize>(),
        names.iter().map(|f| f.roads.len()).sum::<usize>(),
    );
    zone.routes = list;
    Ok(names)
}

/// The name index's files (spec 4.7.5 E4) written into the version's
/// folder; prints their sizes against the graph blocks'.
fn report_names(names: &[(String, Vec<u8>)], blocks_bytes: u64) {
    let (l0, l1): (Vec<_>, Vec<_>) = names.iter().partition(|(p, _)| p.ends_with(".0.ocwnames"));
    let sum = |v: &[&(String, Vec<u8>)]| v.iter().map(|(_, b)| b.len() as u64).sum::<u64>();
    let (a, b) = (sum(&l0), sum(&l1));
    let largest = names.iter().map(|(_, b)| b.len()).max().unwrap_or(0);
    println!(
        "name index: {} file(s), places and major roads {:.1} kB, streets {:.1} kB (largest file {:.1} kB); {:.2} % of the graph blocks ({:.1} MB)",
        names.len(),
        a as f64 / 1e3,
        b as f64 / 1e3,
        largest as f64 / 1e3,
        if blocks_bytes > 0 {
            (a + b) as f64 * 100.0 / blocks_bytes as f64
        } else {
            0.0
        },
        blocks_bytes as f64 / 1e6
    );
}

/// The checked root of the version in `dir` and its grid index (from the
/// block manifests in `dir`). The signature is checked against `trust`;
/// a root by a key not in it is read with a warning (the publisher's own
/// tools), a damaged one refused.
pub fn read_root(
    dir: &Path,
    trust: &ocw_world::manifest::TrustStore,
) -> Result<(ocw_world::grid::root::OpenedRoot, Option<GridIndex>), String> {
    use ocw_world::grid::root;
    let p = dir.join(root::ROOT_FILE);
    let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let opened = root::open_root(
        &bytes,
        trust,
        now,
        ocw_world::manifest::UnsignedPolicy::Warn,
    )
    .map_err(|e| format!("{}: {e}", p.display()))?;
    if let ocw_world::manifest::TrustStatus::Untrusted(why) = &opened.trust
        && !trust.roots.is_empty()
    {
        eprintln!("warning: {}: {why}", p.display());
    }
    let mut manifests = Vec::with_capacity(opened.root.manifests.len());
    for r in &opened.root.manifests {
        let mp = dir.join(&r.path);
        let b = std::fs::read(&mp).map_err(|e| format!("{}: {e}", mp.display()))?;
        manifests.push(opened.manifest(r, &b)?);
    }
    let ix = opened.index(&manifests)?;
    Ok((opened, ix.grid))
}

/// `world-builder grid-routes` (spec 4.7.4 *The route list in the root*):
/// adds the route list of every zone to the existing signed root of the
/// version in `dir` – read from its graph blocks, nothing else changed but
/// the signing time – and signs it again with `key` (`out`: where to write
/// it, default `dir/root.json`). The root's SHA-256 changes: servers and
/// rides pinned to the old root ride the old one until they open the new.
pub fn add_routes(
    dir: &Path,
    key: &ocw_world::manifest::SigningKeyPair,
    out: Option<&Path>,
) -> Result<(), String> {
    use ocw_world::grid::root;
    let t0 = std::time::Instant::now();
    let (opened, grid) = read_root(dir, &ocw_world::manifest::TrustStore::default())?;
    let mut r = opened.root.clone();
    let Some(grid) = grid else {
        return Err(format!("{}: the root lists no zone", dir.display()));
    };
    for z in &mut r.zones {
        let mut entry = grid
            .zone(&z.zone)
            .cloned()
            .ok_or_else(|| format!("zone {} is not in the block manifests", z.zone))?;
        let _ = fill_routes(dir, &mut entry)?;
        z.routes = entry.routes;
    }
    r.created_unix_s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let json = root::to_signed_json(&r, key);
    let p = out.map_or_else(|| dir.join(root::ROOT_FILE), Path::to_path_buf);
    std::fs::write(&p, &json).map_err(|e| format!("{}: {e}", p.display()))?;
    println!(
        "{}: version {}, {} route(s) listed, signed again; root SHA-256 {} -> {} ({:.0} ms)",
        p.display(),
        r.version,
        r.zones.iter().map(|z| z.routes.len()).sum::<usize>(),
        opened.sha256,
        ocw_world::manifest::sha256(json.as_bytes()),
        t0.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

/// `world-builder grid-names` (spec 4.7.5 E4): adds the name index to the
/// existing signed root of the version in `dir` – the place and road names
/// of every zone per 64 km square and level, read from its graph blocks
/// and written to `dir/names/` – and signs the root again with `key`
/// (`out`: where to write it, default `dir/root.json`). The square
/// manifests and every other file stay as they are; the root's SHA-256
/// changes.
pub fn add_names(
    dir: &Path,
    key: Option<&ocw_world::manifest::SigningKeyPair>,
    out: Option<&Path>,
) -> Result<(), String> {
    use ocw_world::grid::root;
    let t0 = std::time::Instant::now();
    let (opened, grid) = read_root(dir, &ocw_world::manifest::TrustStore::default())?;
    let Some(grid) = grid else {
        return Err(format!("{}: the root lists no zone", dir.display()));
    };
    let mut names = Vec::new();
    for z in &opened.root.zones {
        let mut entry = grid
            .zone(&z.zone)
            .cloned()
            .ok_or_else(|| format!("zone {} is not in the block manifests", z.zone))?;
        names.extend(fill_routes(dir, &mut entry)?);
    }
    let mut built = root::BuiltRoot {
        root: opened.root.clone(),
        files: Vec::new(),
    };
    built.root.names.clear();
    built.add_names(&names);
    write_files(dir, &built.files)?;
    let blocks_bytes: u64 = grid
        .zones
        .iter()
        .flat_map(|z| &z.blocks)
        .map(|b| b.size)
        .sum();
    report_names(&built.files, blocks_bytes);
    let mut r = built.root;
    r.created_unix_s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let json = match key {
        Some(k) => root::to_signed_json(&r, k),
        None => {
            eprintln!(
                "warning: no --key: root.json is unsigned (a local test site; loads only with the unsigned switch)"
            );
            root::to_unsigned_json(&r)
        }
    };
    let p = out.map_or_else(|| dir.join(root::ROOT_FILE), Path::to_path_buf);
    // A new file (the old root may be a hard link of a served version).
    let _ = std::fs::remove_file(&p);
    std::fs::write(&p, &json).map_err(|e| format!("{}: {e}", p.display()))?;
    println!(
        "{}: version {}, {} name file(s) listed, {}; root SHA-256 {} -> {} ({:.0} ms)",
        p.display(),
        r.version,
        r.names.len(),
        if key.is_some() {
            "signed again"
        } else {
            "UNSIGNED"
        },
        opened.sha256,
        ocw_world::manifest::sha256(json.as_bytes()),
        t0.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

fn read(w: &Path) -> Result<WorldPackage, String> {
    let bytes = std::fs::read(w).map_err(|e| format!("{}: {e}", w.display()))?;
    WorldPackage::from_bytes(&bytes).map_err(|e| format!("{}: {e}", w.display()))
}

/// Blocks over this size get a warning: the streaming client refuses a
/// block over 64 MB (`ocw_worldstore::stream::MAX_BLOCK_BYTES`, spec 4.7.4).
const BLOCK_WARN_BYTES: u64 = 48 << 20;

/// The warning for each block of `zone` near or over the client's limit.
fn big_block_warnings(blocks: &[ocw_world::grid::files::BlockEntry]) -> Vec<String> {
    blocks
        .iter()
        .filter(|b| b.size > BLOCK_WARN_BYTES)
        .map(|b| {
            format!(
                "warning: block {} is {:.1} MB, over 48 MB; the streaming client refuses blocks over 64 MB",
                b.name,
                b.size as f64 / 1e6
            )
        })
        .collect()
}

fn print_blocks(zone: &ZoneEntry) {
    for w in big_block_warnings(&zone.blocks) {
        eprintln!("{w}");
    }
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
    // A package on the grid: its block files with and without the tiles'
    // details (spec 4.7.4 Q11 (a); before: S-3a's transition).
    if matches!(proj, Projection::Utm(u) if ocw_world::grid::on_grid(&u)) {
        use ocw_world::grid::cut::{cut_package_v2, cut_package_with_details};
        use ocw_world::grid::files::write_block;
        let size = |parts: Vec<ocw_world::grid::cut::BlockPart>| -> Result<BTreeMap<String, usize>, String> {
            parts
                .iter()
                .map(|p| Ok((p.block.name(), write_block(p)?.len())))
                .collect()
        };
        let after = size(cut_package_v2(&pkg)?)?;
        let before = size(cut_package_with_details(&pkg)?)?;
        for (name, a) in &after {
            println!(
                "  block file {name}: {:.2} MB without the tiles' details (Q11 (a)), {:.2} MB with them (before)",
                *a as f64 / 1e6,
                before.get(name).copied().unwrap_or(0) as f64 / 1e6
            );
        }
        println!(
            "  block files together {:.1} MB, before Q11 {:.1} MB",
            after.values().sum::<usize>() as f64 / 1e6,
            before.values().sum::<usize>() as f64 / 1e6
        );
    }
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

#[cfg(test)]
mod block_warning_tests {
    use super::*;
    use ocw_world::grid::files::BlockEntry;

    fn block(name: &str, mb: u64) -> BlockEntry {
        BlockEntry {
            name: name.into(),
            path: format!("{name}.ocwblock"),
            size: mb << 20,
            sha256: ocw_world::manifest::sha256(b""),
            tiles: 1,
        }
    }

    #[test]
    fn blocks_over_48_mb_are_warned_about() {
        let w = big_block_warnings(&[block("a", 10), block("b", 48), block("c", 49)]);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("block c") && w[0].contains("64 MB"), "{w:?}");
    }
}
