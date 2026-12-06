//! `world-builder lod` (spec 4.7.4 S-3b): the far view's L1 / L2 pyramid of
//! a version – L1 (4 km, 100 m grid) from the level-0 tiles of the given
//! worlds (packages, UTM or local rule, or grid folders), L2 (16 km, 400 m)
//! from 16 L1 tiles, and around them, out to `--l1-km` / `--l2-km` from the
//! built area (and any `--around` point), from a DEM (SRTM `.hgt`) and ESA
//! WorldCover alone. Writes `lod/L1|L2/<zone>/<e>_<n>.ocwlod` and
//! `lod.json` into `--out`; prints the counts, sizes, time and peak memory.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ocw_world::WorldPackage;
use ocw_world::geo::UtmZone;
use ocw_world::lod::build::{GroundSource, PackageGround, build_l2, build_tile, l1_of_package};
use ocw_world::lod::index::{
    LOD_INDEX_FILE, LOD_INDEX_FORMAT, LodEntry, LodIndex, licence_level0, licence_srtm,
    licence_worldcover,
};
use ocw_world::lod::{Level, LodName, LodTile, tiles_within};
use ocw_world::manifest::sha256;
use ocw_worldgen::dem::Dem;
use ocw_worldgen::far_sources::{CoverTile, DemGround, cover_tiles, read_hgt_dir};

pub struct LodArgs {
    pub worlds: Vec<PathBuf>,
    pub dem: Option<PathBuf>,
    pub cover: Option<PathBuf>,
    pub around: Vec<(f64, f64)>,
    pub zone: Option<String>,
    pub l1_km: f64,
    pub l2_km: f64,
    pub version: String,
    pub out: PathBuf,
    pub threads: usize,
}

fn read_world(w: &Path) -> Result<WorldPackage, String> {
    let spec = w.to_string_lossy();
    if let Some(g) = ocw_worldstore::stream::file::grid_spec(&spec) {
        let opts = ocw_worldstore::LoadOptions::new(
            Default::default(),
            ocw_worldstore::WorldCache::new(std::env::temp_dir()),
        );
        return ocw_worldstore::stream::file::load_grid(&g, &opts)
            .map(|l| l.package)
            .map_err(|e| format!("{}: {e}", w.display()));
    }
    let bytes = std::fs::read(w).map_err(|e| format!("{}: {e}", w.display()))?;
    WorldPackage::from_bytes(&bytes).map_err(|e| format!("{}: {e}", w.display()))
}

/// The box of a package's tiles in the zone's metres (w, s, e, n).
fn zone_box(pkg: &WorldPackage, zone: UtmZone) -> [f64; 4] {
    let proj = pkg.projection();
    let size = f64::from(pkg.tile_size_m);
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for k in pkg.tiles.keys() {
        let o = k.origin(size);
        for (dx, dz) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            let (lat, lon) = proj.unproject([o[0] + dx * size, o[1] + dz * size]);
            let (e, n) = zone.forward(lat, lon);
            b = [b[0].min(e), b[1].min(n), b[2].max(e), b[3].max(n)];
        }
    }
    b
}

fn overlaps(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// The peak resident memory of this process (MB; Linux).
fn peak_mb() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let l = s.lines().find(|l| l.starts_with("VmHWM:"))?;
    let kb: f64 = l.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb / 1024.0)
}

pub fn run(a: &LodArgs) -> Result<(), String> {
    let t0 = std::time::Instant::now();
    let pkgs: Vec<WorldPackage> = a
        .worlds
        .iter()
        .map(|w| read_world(w))
        .collect::<Result<_, _>>()?;
    let zone = match &a.zone {
        Some(z) => UtmZone::parse(z).ok_or_else(|| format!("bad zone {z}"))?,
        None => match (pkgs.first(), a.around.first()) {
            (Some(p), _) => {
                let (lat, lon) = p.projection().origin();
                UtmZone::of(lat, lon)
            }
            (None, Some(&(lat, lon))) => UtmZone::of(lat, lon),
            _ => return Err("give --world or --around".into()),
        },
    };
    let dem: Option<Dem> = a.dem.as_deref().map(read_hgt_dir).transpose()?;
    let covers: Vec<CoverTile> = match &a.cover {
        Some(d) => cover_tiles(d)?,
        None => Vec::new(),
    };
    let t_read = t0.elapsed().as_secs_f64();
    println!(
        "lod: zone {}, {} world(s), DEM {}, {} WorldCover tile(s) (read in {:.1} s)",
        zone.label(),
        pkgs.len(),
        if dem.is_some() { "yes" } else { "no" },
        covers.len(),
        t_read
    );
    let boxes: Vec<[f64; 4]> = pkgs.iter().map(|p| zone_box(p, zone)).collect();
    // The built L1 squares, and the centres the rings are measured from.
    let mut built: BTreeSet<LodName> = BTreeSet::new();
    for p in &pkgs {
        built.extend(l1_of_package(p, zone));
    }
    let mut centres: Vec<(f64, f64)> = built
        .iter()
        .map(|n| {
            let r = n.rect_m();
            ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0)
        })
        .collect();
    for &(lat, lon) in &a.around {
        centres.push(zone.forward(lat, lon));
    }
    let half = Level::L1.size_m() / 2.0 * std::f64::consts::SQRT_2;
    let mut l1: BTreeSet<LodName> = built.clone();
    let mut l2: BTreeSet<LodName> = BTreeSet::new();
    if dem.is_some() || !covers.is_empty() {
        for &(e, n) in &centres {
            l1.extend(tiles_within(Level::L1, zone, e, n, a.l1_km * 1000.0 + half));
        }
    }
    for &(e, n) in &centres {
        l2.extend(tiles_within(Level::L2, zone, e, n, a.l2_km * 1000.0 + half));
    }
    if dem.is_none() && covers.is_empty() {
        // Without a DEM only the L2 squares over the built L1s.
        l2.retain(|t| built.iter().any(|b| b.parent() == *t));
    }
    // L1, rows of squares to each thread (the WorldCover chunks stay warm).
    let mut l1_list: Vec<LodName> = l1.into_iter().collect();
    l1_list.sort_by_key(|n| (std::cmp::Reverse(n.n_km), n.e_km));
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<LodTile>> = Mutex::new(Vec::new());
    let t1 = std::time::Instant::now();
    let threads = a.threads.max(1);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let grounds: Vec<PackageGround> = pkgs.iter().map(PackageGround::new).collect();
                let demg = dem.as_ref().map(|d| DemGround::new(d, &covers));
                loop {
                    let i = next.fetch_add(8, Ordering::Relaxed);
                    if i >= l1_list.len() {
                        break;
                    }
                    let mut mine = Vec::new();
                    for name in &l1_list[i..(i + 8).min(l1_list.len())] {
                        let r = name.rect_m();
                        let mut layers: Vec<&dyn GroundSource> = Vec::new();
                        for (g, b) in grounds.iter().zip(&boxes) {
                            if overlaps(*b, r) {
                                layers.push(g);
                            }
                        }
                        if let Some(d) = &demg {
                            layers.push(d);
                        }
                        let t = build_tile(*name, &layers);
                        if t.has_data() {
                            mine.push(t);
                        }
                    }
                    done.lock().unwrap().extend(mine);
                }
            });
        }
    });
    let l1_tiles: HashMap<LodName, Arc<LodTile>> = done
        .into_inner()
        .unwrap()
        .into_iter()
        .map(|t| (t.name, Arc::new(t)))
        .collect();
    let t_l1 = t1.elapsed().as_secs_f64();
    // L2 from the L1 tiles, the DEM between.
    let t2 = std::time::Instant::now();
    let mut l2_list: Vec<LodName> = l2.into_iter().collect();
    l2_list.sort_by_key(|n| (std::cmp::Reverse(n.n_km), n.e_km));
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<LodTile>> = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let demg = dem.as_ref().map(|d| DemGround::new(d, &covers));
                let fallback: Vec<&dyn GroundSource> =
                    demg.iter().map(|d| d as &dyn GroundSource).collect();
                let get = |n: &LodName| l1_tiles.get(n).cloned();
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(name) = l2_list.get(i) else { break };
                    let t = build_l2(*name, &get, &fallback);
                    if t.has_data() {
                        done.lock().unwrap().push(t);
                    }
                }
            });
        }
    });
    let l2_tiles = done.into_inner().unwrap();
    let t_l2 = t2.elapsed().as_secs_f64();
    // Write.
    let mut entries = Vec::new();
    let mut sizes: BTreeMap<(Level, &'static str), (usize, u64)> = BTreeMap::new();
    let mut all: Vec<&LodTile> = l1_tiles.values().map(|t| t.as_ref()).collect();
    all.extend(l2_tiles.iter());
    all.sort_by_key(|t| t.name);
    for t in all {
        let bytes = t.encode();
        let p = a.out.join(t.name.path());
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        std::fs::write(&p, &bytes).map_err(|e| format!("{}: {e}", p.display()))?;
        let s = sizes.entry((t.name.level, t.sources.label())).or_default();
        s.0 += 1;
        s.1 += bytes.len() as u64;
        entries.push(LodEntry {
            name: t.name.name(),
            path: t.name.path(),
            size: bytes.len() as u64,
            sha256: sha256(&bytes),
            from: t.sources.label().into(),
            sea: t.sea,
        });
    }
    let mut licences = Vec::new();
    if !pkgs.is_empty() {
        licences.push(licence_level0());
    }
    if dem.is_some() {
        licences.push(licence_srtm());
    }
    if !covers.is_empty() {
        licences.push(licence_worldcover());
    }
    let mut source: Vec<String> = pkgs.iter().map(|p| p.name.clone()).collect();
    if dem.is_some() {
        source.push("SRTM".into());
    }
    if !covers.is_empty() {
        source.push("ESA WorldCover".into());
    }
    let index = LodIndex {
        format: LOD_INDEX_FORMAT,
        version: a.version.clone(),
        source: source.join(" + "),
        licences,
        tiles: entries,
    };
    let p = a.out.join(LOD_INDEX_FILE);
    std::fs::write(&p, index.to_json()).map_err(|e| format!("{}: {e}", p.display()))?;
    for ((level, from), (n, b)) in &sizes {
        println!(
            "  {} from {from}: {n} tiles, {:.2} MB ({:.1} kB each)",
            level.label(),
            *b as f64 / 1e6,
            *b as f64 / 1e3 / *n as f64
        );
    }
    // The land classes over all L1 tiles (a check of the sources).
    let mut hist = [0u64; 256];
    for t in l1_tiles.values() {
        for &c in &t.classes {
            hist[c as usize] += 1;
        }
    }
    let sum: u64 = hist.iter().sum::<u64>().max(1);
    let mut line: Vec<(u64, String)> = (0..256)
        .filter(|&c| hist[c] * 200 >= sum)
        .map(|c| {
            let name = ocw_world::landuse::LandClass::from_code(c as u8)
                .map_or_else(|| "none".to_string(), |l| format!("{l:?}"));
            (
                hist[c],
                format!("{name} {:.1} %", hist[c] as f64 * 100.0 / sum as f64),
            )
        })
        .collect();
    line.sort_by_key(|a| std::cmp::Reverse(a.0));
    println!(
        "  L1 land classes: {}",
        line.into_iter().map(|l| l.1).collect::<Vec<_>>().join(", ")
    );
    let total: u64 = sizes.values().map(|v| v.1).sum();
    println!(
        "wrote {} L1 and {} L2 tiles ({:.1} MB) and {} into {}: L1 in {:.1} s ({} threads), L2 in {:.1} s, all {:.1} s, peak memory {}",
        l1_tiles.len(),
        l2_tiles.len(),
        total as f64 / 1e6,
        LOD_INDEX_FILE,
        a.out.display(),
        t_l1,
        threads,
        t_l2,
        t0.elapsed().as_secs_f64(),
        peak_mb().map_or("?".into(), |m| format!("{m:.0} MB"))
    );
    Ok(())
}
