//! World builder (spec §4.2): runs on the build machines and turns OSM
//! extracts and elevation data into world packages.
//!
//! ```text
//! world-builder graph [--pbf data/pilot/liechtenstein.osm.pbf] [--poly data/pilot/liechtenstein.poly | --bbox S,W,N,E] [--svg graph.svg]
//! world-builder gpx --world PKG --gpx FILE [--name NAME] [--route-file FILE]   # GPX → package route
//! world-builder routes --world PKG [--from OLD_PKG] [--remove NAME] [--export-gpx]
//! world-builder gpx-routes --world PKG --dir routes/WORLD [--dry-run]   # the routes of routes/WORLD/*.gpx, matched strictly
//! world-builder route-index [--world ID|grid:ROOT[#ZONE] --gpx-dir DIR]... [--grid ROOT[#ZONE]]... --out DIR [--key KEY]   # a route library tree of several worlds (routes.json, spec 4.7.1, 4.7.4)
//! world-builder grid-routes DIR --key KEY [--out FILE]   # add the route list to a version's signed root and sign it again (spec 4.7.4)
//! world-builder earth merge --earth DIR --region VERSION_DIR --name NAME --key KEY [--contracts DIR]   # a region into the signed earth root, on marge (spec 4.7.5 E4b)
//! world-builder earth verify DIR [--objects]   # the earth root's signature, super-squares and square manifests
//! world-builder earth publish EARTH --to SITE_DIR | --plan FILE [--dry-run]   # the earth folder to a files site, incrementally, root last (spec 4.7.5 E4d)
//! world-builder earth gc DIR [--keep V]… [--delete]   # the site's files no kept earth version names
//! world-builder route --world PKG --from LAT,LON --to LAT,LON --name NAME
//! world-builder route [--pbf ... --poly ... --bbox S,W,N,E --origin LAT,LON] --from ... --to ... --out FILE.route
//! world-builder areas --pbf FILE --at LAT,LON        # land-use diagnostics
//! world-builder areas-index --world PKG… --osm FILE… --out DIR   # the region picker's area index (spec 4.7.4 R-1)
//! world-builder package [--id europe/liechtenstein] [--sign-key KEY] [--bbox S,W,N,E] [--origin LAT,LON]
//! world-builder keys init-root --name "OCW root"     (once, then keep root.key offline)
//! world-builder keys new-signing --name "builds 2026" [--days 365]
//! world-builder keys init-user --name "Ada Rider"  (your own key for worlds you share, spec §4.7)
//! world-builder keys fingerprint FILE               (a key file's, a package's or a manifest's)
//! world-builder sign --key KEY PKG | verify PKG | publish PKG --out DIR | diff OLD NEW
//! world-builder package … --patch FILE.ocwpatch      (world patches, spec §14 Phase 16 16C)
//! world-builder roads [--pbf … --poly … --projection utm] [--bbox S,W,N,E] --out REGION.ocwroads   (spec 4.7.3 Q7 (C) pass 1)
//! world-builder package --roads REGION.ocwroads --bbox S,W,N,E --out PIECE.ocwpkg  (pass 2: one piece)
//! world-builder patch check --world PKG FILE [--pbf PBF]
//! world-builder recipe write --world PKG --log FILE   (the build recipe, spec 16H Q17; OCW_RECIPE_LOG)
//! world-builder condition --world PKG [--pbf PBF…]   (road condition RCND, smoothness report)
//! world-builder zone-seams --world ZONE_A.ocwpkg --across ZONE_B.ocwpkg   (roads across a UTM-zone border on one seam, 4.8.10 W2c (6))
//! ```

mod areas_index_cmd;
#[cfg(test)]
mod barrier_cut_tests;
mod buildings_cmd;
mod buildings_on_roads_cmd;
mod catalogue_cmd;
mod clear_cmd;
mod dist;
mod earth_cmd;
mod earth_publish;
mod fences_cmd;
mod gradient_cmd;
mod grid_cmd;
mod ground_marks;
mod holes_cmd;
mod incremental_cmd;
mod junction_steps_cmd;
mod light_cmd;
mod lod_cmd;
mod parked_cmd;
mod patch_cmd;
#[cfg(test)]
mod place_kerbs_tests;
#[cfg(test)]
mod place_markings_tests;
mod places_cmd;
mod plants_cmd;
mod profile_causes_cmd;
mod quality_cmd;
mod recipe_cmd;
mod road_blocks_cmd;
mod road_rules_cmd;
#[cfg(test)]
mod road_rules_gate_tests;
mod roads_cmd;
#[cfg(test)]
mod roads_free_tests;
mod roofs_cmd;
mod route_index_cmd;
mod steep_cmd;
mod traffic_counts_cmd;
mod walls_cmd;
#[cfg(test)]
mod zone_seam_tests;

use std::path::PathBuf;
use std::time::Instant;

use clap::{Parser, Subcommand};
use ocw_worldgen::build::{Polygon, Region, build_road_graph, build_road_graph_with};
use ocw_worldgen::dem::{Dem, GridTile, HgtTile};
use ocw_worldgen::osm::OsmData;
use ocw_worldgen::patch::Patching;
use ocw_worldgen::profile::add_profiles;
use ocw_worldgen::stages::{
    end as stage_end, note as stage_note, start as stage_start, time as stage,
};

/// jemalloc on Linux (spec 4.7 *Build memory*): the stages free large
/// inputs (the raw OSM areas, the DEM) and glibc's malloc kept much of it
/// resident; jemalloc gives it back (its background thread, `thp:never`
/// from `.cargo/config.toml`, as in the game server, spec 11.5).
#[cfg(target_os = "linux")]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;
use ocw_worldgen::svg::{Colouring, graph_svg_with};

#[derive(Parser)]
#[command(about = "OCW world builder (spec §4)")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
    /// The invariants after every build stage and post-step (spec 4.8.10
    /// W1, Q4 (a)): `fail` – a safety class whose stage is built fails at
    /// its first finding, the pending ones are reported; `strict` – every
    /// safety class fails; `report` – measure only.
    #[arg(long, global = true, default_value = "fail")]
    invariants: ocw_worldgen::findings::Mode,
    /// How the road heights are made (spec 4.8.10 B3, W3): `solve` – the
    /// joint height solve of every road and junction surface, nothing
    /// writes a road height after it; `legacy` – the chain it replaced
    /// (ties, easing, curves, through kinks, reconciliation, the patch's
    /// points last), kept only to measure test builds before / after.
    #[arg(long, global = true, default_value = "solve")]
    heights: Heights,
    /// Threads for the road height solve's 16 km blocks (spec 4.8.10 B3,
    /// 4.7 *Checkerboard height solve*): `0` (default) - all cores; `N` - N
    /// threads; `1` - one block after the other, one block in memory at a
    /// time. The heights are the same bits for every count; the blocks
    /// running at once stay within `--solve-mem-gb`.
    #[arg(long, global = true, default_value_t = 0)]
    solve_threads: usize,
    /// The road height solve's block order (spec 4.7 *Checkerboard height
    /// solve*): `checkerboard` (default; four colours, each colour's blocks
    /// at once) or `sequential` (rows south to north, the order before
    /// v10.91; for comparisons). The order defines the heights.
    #[arg(long, global = true, value_enum, default_value_t = SolveOrderArg::Checkerboard)]
    solve_order: SolveOrderArg,
    /// Memory the road height solve's blocks running at once may take
    /// together (GB; each block estimated from its unknowns, about 2.5 GB
    /// for the biggest of Black Forest north); `0` (default) - half of the
    /// memory available when the solve starts.
    #[arg(long, global = true, default_value_t = 0.0)]
    solve_mem_gb: f64,
}

/// The height solve's block order (`--solve-order`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum SolveOrderArg {
    Checkerboard,
    Sequential,
}

static SOLVE_ORDER: std::sync::OnceLock<SolveOrderArg> = std::sync::OnceLock::new();
static SOLVE_MEM: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How the road heights are made (`--heights`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
enum Heights {
    #[default]
    Solve,
    Legacy,
}

static HEIGHTS: std::sync::OnceLock<Heights> = std::sync::OnceLock::new();

static SOLVE_THREADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);

fn heights() -> Heights {
    HEIGHTS.get().copied().unwrap_or_default()
}

#[derive(Subcommand)]
enum Cmd {
    /// Build the road graph of a region and print its statistics.
    Graph {
        #[command(flatten)]
        src: SourceArgs,
        /// Region as south,west,north,east in degrees instead of --poly.
        #[arg(long, value_parser = parse_bbox)]
        bbox: Option<Region>,
        /// Write an SVG map of the graph, coloured by road class.
        #[arg(long)]
        svg: Option<PathBuf>,
        /// Write an SVG map coloured by gradient.
        #[arg(long)]
        svg_grade: Option<PathBuf>,
        /// List the roads within 40 m of local x,z (diagnostics).
        #[arg(long, value_parser = parse_xz)]
        probe: Option<(f64, f64)>,
    },
    /// Build the world package of a region: road-conformed terrain and road
    /// strips in 1 km tiles (spec §4.5, §4.7).
    Package {
        #[command(flatten)]
        src: SourceArgs,
        #[arg(long, default_value = "Liechtenstein")]
        name: String,
        /// Terrain samples per 1 km tile side (201 = the 5 m grid of
        /// spec 4.3 *Resolution decision*; 101 = the former 10 m grid).
        #[arg(long, default_value_t = ocw_world::grid::GRID_SAMPLES)]
        samples: u32,
        /// Extra ring of terrain-only tiles around the roads.
        #[arg(long, default_value_t = 2)]
        margin_tiles: i32,
        /// Only the tiles within --margin-tiles of a road, not the whole
        /// box of the roads (islands: no tiles of open sea, spec §4.7).
        #[arg(long)]
        tiles_near_roads: bool,
        /// --tiles-near-roads plus every tile of the box with land
        /// (natural ground above 1 m), so mountains far from roads are in
        /// the package and only the open sea stays out (spec §4.7).
        #[arg(long)]
        land_tiles: bool,
        /// Land-use cells per tile side (200 = 5 m splat map).
        #[arg(long, default_value_t = ocw_worldgen::landuse::CELLS)]
        landuse_cells: u32,
        /// Leave out land use and buildings (roads and terrain only).
        #[arg(long)]
        no_areas: bool,
        /// Pilot detailed streams and small ponds on the 5 m Earth grid.
        /// Keep the original terrain and water for older clients.
        #[arg(long, conflicts_with_all = ["no_areas", "no_clean"])]
        water_detail: bool,
        /// Skip the world cleaning passes (spec §4.8): the package as
        /// before v2.39, e.g. for before/after comparisons.
        #[arg(long)]
        no_clean: bool,
        /// Only the part of the --poly region inside this box
        /// (south,west,north,east): splits a region into neighbouring
        /// packages that share the border line (spec §2.2.2).
        #[arg(long, value_parser = parse_bbox)]
        bbox: Option<Region>,
        /// Projection origin of the local metres (lat,lon; default: the
        /// region's centre). Neighbouring packages built with the same
        /// origin share their metres and tile grid exactly.
        #[arg(long, value_parser = parse_latlon)]
        origin: Option<(f64, f64)>,
        /// Map projection of the package's metres (spec 4.7.3 KP): `local`
        /// (the rule around the origin, every package so far), `utm` (UTM
        /// in the origin's zone, its false origin the grid's whole
        /// kilometre near --origin) or `utm32n` / `utm:28N` (a zone).
        /// Packages that join must share it (`lint --set` checks).
        #[arg(long, default_value = "local", value_parser = ocw_worldgen::build::ProjectionChoice::parse)]
        projection: ocw_worldgen::build::ProjectionChoice,
        /// IANA time zone of the area (spec §14 Phase 9; default: the zone
        /// of the region at the origin, e.g. Europe/Vaduz, Europe/Berlin,
        /// Atlantic/Canary).
        #[arg(long, value_name = "ZONE")]
        time_zone: Option<String>,
        #[arg(long, default_value = "data/pilot/liechtenstein.ocwpkg")]
        out: PathBuf,
        #[command(flatten)]
        manifest: ManifestOpts,
        /// Sign the manifest with this signing key (from `keys new-signing`);
        /// without it the manifest is written unsigned.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
        /// Also write the build's stage profile (time, CPU, peak memory per
        /// stage; always printed at the end) as JSON to this file.
        #[arg(long, value_name = "FILE")]
        profile: Option<PathBuf>,
        /// World patch (`.ocwpatch`, spec §14 Phase 16 16C) applied after
        /// reading OSM and before meshing; repeat to stack patches (in
        /// order). Operations whose target is gone are reported.
        #[arg(long = "patch", value_name = "FILE")]
        patch: Vec<PathBuf>,
        /// Fail – before the package is written – when an operation of a
        /// patch lost its target (a road gone in this OSM data): our
        /// official builds (16H Q7 (a)); without it only a warning (users'
        /// builds in OCW Studio).
        #[arg(long)]
        strict_patch: bool,
        /// Memory for the --dem grid heights (MB): a larger DTM is parked
        /// in a scratch file and its recently used tiles kept in this much
        /// memory (spec 4.7 *Build memory*; the heights stay the same).
        #[arg(long, value_name = "MB", default_value_t = 256)]
        dem_cache_mb: u64,
        /// Folder of that scratch file (default: the folder of --out).
        #[arg(long, value_name = "DIR")]
        dem_spill_dir: Option<PathBuf>,
        /// Build one piece of a large region on its solved roads (spec
        /// 4.7.3 Q7 (C), pass 2): FILE from `world-builder roads`; no graph
        /// is built or solved here, the region's whole graph, junction
        /// rules and places are taken as they are, and only the ground of
        /// the --bbox piece (the tiles whose middle lies in it) plus
        /// --piece-margin-tiles around it is built, each tile exactly as
        /// the whole region's package has it. The projection, region and
        /// time zone come from FILE.
        #[arg(long, value_name = "FILE", conflicts_with_all = ["origin", "patch", "time_zone"])]
        roads: Option<PathBuf>,
        /// With --roads: the ring of tiles built around the piece's own
        /// tiles (2 = 2 km), so the ground stages of the own tiles read
        /// the same neighbours as in the whole region (a bank's slope
        /// reads the ground up to 2 tiles away, `shore::SLOPE_REACH_TILES`).
        #[arg(long, default_value_t = 2, requires = "roads")]
        piece_margin_tiles: i32,
    },
    /// The solved roads of a whole region (spec 4.7.3 Q7 (C), pass 1): the
    /// road graph with its cleaning, bridges, the joint height solve (its
    /// 16 km blocks on the grid's absolute lines with --projection utm),
    /// the junction rules and places (JNCT) and the roads' OSM layers,
    /// written as one roads file – a package without tiles – that every
    /// piece's `package --roads FILE --bbox PIECE` builds its ground on.
    Roads {
        #[command(flatten)]
        src: SourceArgs,
        #[arg(long, default_value = "Liechtenstein")]
        name: String,
        /// Only the part of the --poly region inside this box
        /// (south,west,north,east), as `package --bbox` but without a
        /// context: the box is the whole region its pieces partition.
        #[arg(long, value_parser = parse_bbox)]
        bbox: Option<Region>,
        /// Projection origin of the local metres (lat,lon; default: the
        /// region's centre); as `package --origin`.
        #[arg(long, value_parser = parse_latlon)]
        origin: Option<(f64, f64)>,
        /// Map projection, as `package --projection`; the pieces take it
        /// from the file. A grid build needs `utm`.
        #[arg(long, default_value = "local", value_parser = ocw_worldgen::build::ProjectionChoice::parse)]
        projection: ocw_worldgen::build::ProjectionChoice,
        /// IANA time zone (default: the region's at the origin).
        #[arg(long, value_name = "ZONE")]
        time_zone: Option<String>,
        /// Skip the world cleaning passes (as `package --no-clean`; the
        /// pieces must be built with it too).
        #[arg(long)]
        no_clean: bool,
        /// Terrain samples per tile side of the pieces (as `package
        /// --samples`): the water levels are made for its grid.
        #[arg(long, default_value_t = ocw_world::grid::GRID_SAMPLES)]
        samples: u32,
        /// The tile cover of the whole region, as `package
        /// --margin-tiles` (the pieces must be built with the same): the
        /// bus stops, car parks and aerodromes are those on its tiles.
        #[arg(long, default_value_t = 2)]
        margin_tiles: i32,
        /// As `package --tiles-near-roads`.
        #[arg(long)]
        tiles_near_roads: bool,
        /// As `package --land-tiles`.
        #[arg(long)]
        land_tiles: bool,
        #[arg(long, value_name = "FILE")]
        out: PathBuf,
        /// The stage profile as JSON (as `package --profile`).
        #[arg(long, value_name = "FILE")]
        profile: Option<PathBuf>,
        /// As `package --dem-cache-mb`.
        #[arg(long, value_name = "MB", default_value_t = 256)]
        dem_cache_mb: u64,
        /// As `package --dem-spill-dir` (default: the folder of --out).
        #[arg(long, value_name = "DIR")]
        dem_spill_dir: Option<PathBuf>,
        /// The block-local roads (spec 4.7.5 E1): the road graph cut at the
        /// grid's 8 km block lines and every block's heights solved on its
        /// own, meeting its neighbours at their border contracts (needs
        /// `--projection utm`; only 8 is accepted).
        #[arg(long, value_name = "KM", value_parser = clap::builder::RangedI64ValueParser::<i32>::new().range(8..=8))]
        block_km: Option<i32>,
        /// With --block-km: the border contracts' folder – the contracts of
        /// blocks built before are held, this run's are written there.
        #[arg(long, value_name = "DIR", requires = "block_km")]
        contracts: Option<PathBuf>,
        /// With --block-km: the global edge id index's folder (W2 (a)):
        /// ids another road holds are re-salted, the index updated.
        #[arg(long, value_name = "DIR", requires = "block_km")]
        ids: Option<PathBuf>,
        /// With --block-km: solve only these blocks (comma-separated,
        /// `32N/456/5400/8`); the others count as built elsewhere and their
        /// contracts come from --contracts.
        #[arg(
            long,
            value_name = "BLOCKS",
            value_delimiter = ',',
            requires = "block_km"
        )]
        only_blocks: Vec<String>,
        /// With --block-km: the block-local pass's report as JSON.
        #[arg(long, value_name = "FILE", requires = "block_km")]
        block_report: Option<PathBuf>,
        /// With --block-km --contracts: `auto` (default) – a region none
        /// of whose blocks is in --contracts yet is solved whole and its
        /// contracts and block states written; one built before solves
        /// only its dirty blocks, block by block, the others keep their
        /// stored heights (spec 4.7.5 E1); `local` – every block solved
        /// block by block with its margin (also with --only-blocks).
        #[arg(long, value_name = "MODE", default_value = "auto", value_parser = ["auto", "local"], requires = "block_km")]
        block_mode: String,
        /// With --block-km: the margin of a block's solve in the block by
        /// block modes – the neighbours' roads this far around a block
        /// are solved with it (m; spec 4.7.5 E1 Q3 (b)).
        #[arg(long, value_name = "M", default_value_t = ocw_worldgen::road_blocks::MARGIN_M, requires = "block_km")]
        block_margin: f64,
        /// A test hook: the reference heights of this OSM way's edges
        /// lifted by a bump of up to 0.5 m before the solve (a one-road
        /// change for measuring a rebuild; never in a real build); `0`:
        /// the longest road wholly inside one block.
        #[arg(long, value_name = "WAY", hide = true, requires = "block_km")]
        test_road_change: Option<i64>,
    },
    /// Compares a block-local roads file (`roads --block-km 8`) with the
    /// whole-region reference (`roads`): heights every 5 m, near the block
    /// lines, and the steps and grade kinks where roads cross a line; with
    /// --rebuilt, a run of --only-blocks put into the first build (spec
    /// 4.7.5 E1).
    RoadsCompare {
        #[arg(long, value_name = "FILE")]
        reference: PathBuf,
        #[arg(long, value_name = "FILE")]
        local: PathBuf,
        #[arg(long, value_name = "FILE", requires = "rebuilt_report")]
        rebuilt: Option<PathBuf>,
        /// The --rebuilt run's --block-report (the edges it solved).
        #[arg(long, value_name = "FILE", requires = "rebuilt")]
        rebuilt_report: Option<PathBuf>,
        /// The blocks the --rebuilt run solved.
        #[arg(long, value_delimiter = ',', requires = "rebuilt")]
        blocks: Vec<String>,
        #[arg(long, value_name = "FILE")]
        json: Option<PathBuf>,
        /// The heights of both files along the road nearest --profile-at
        /// (UTM E,N; default: where they differ most), 400 m each way, as
        /// CSV (for a profile plot near a block line).
        #[arg(long, value_name = "FILE")]
        profile_csv: Option<PathBuf>,
        #[arg(long, value_name = "E,N", requires = "profile_csv")]
        profile_at: Option<String>,
    },
    /// World patches (spec §14 Phase 16 16C).
    Patch {
        #[command(subcommand)]
        command: patch_cmd::PatchCmd,
    },
    /// The build recipe shipped next to a package (spec 16H Q17 (a)).
    Recipe {
        #[command(subcommand)]
        command: recipe_cmd::RecipeCmd,
    },
    /// Key management (spec §4.7): an offline root key signs online
    /// signing keys; signing keys sign package manifests.
    Keys {
        #[command(subcommand)]
        command: KeysCmd,
    },
    /// Write the package's manifest (`PKG.manifest.json`: id, version,
    /// attribution, SHA-256 of the file and its tile chunks) and sign it.
    Sign {
        package: PathBuf,
        /// Signing key file (from `keys new-signing`).
        #[arg(long, value_name = "KEY")]
        key: PathBuf,
        #[command(flatten)]
        manifest: ManifestOpts,
    },
    /// The earth root (spec 4.7.5 E4b): one signed `earth/root.json` over
    /// super-squares and square manifests; `merge` adds a region's signed
    /// version (on marge only, under a lock), `verify` checks a folder.
    Earth {
        #[command(subcommand)]
        command: EarthCmd,
    },
    /// Check a package against its manifest and the signature chain;
    /// exits 1 unless intact and signed by a trusted root.
    Verify {
        package: PathBuf,
        /// Also trust this root public key file (repeatable).
        #[arg(long, value_name = "FILE")]
        trust_root: Vec<PathBuf>,
        /// Do not trust the development roots.
        #[arg(long)]
        no_dev_root: bool,
        /// Accept intact but unsigned / untrusted packages (exit 0).
        #[arg(long)]
        allow_unsigned: bool,
    },
    /// Copy a package and its manifest into DIR/<id>/<version>/, the
    /// layout clients download from (`ocw-desktop --fetch-world URL`).
    Publish {
        package: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Write the signed world catalogue (`catalogue.json`) of a publish
    /// tree DIR: every `…/<id>/<version>/manifest.json` under it (spec
    /// 4.7.1 W1; the beta signs with the preview key, Q5 (c)).
    Catalogue {
        dir: PathBuf,
        /// Signing key file (from `keys new-signing`); unsigned without.
        #[arg(long, value_name = "KEY")]
        key: Option<PathBuf>,
        /// The root the key belongs to, as the catalogue names it.
        #[arg(long, default_value = "preview")]
        root: String,
        /// A mirror with the same file names under BASE/<the world's
        /// folder> (repeatable).
        #[arg(long, value_name = "BASE")]
        mirror_url: Vec<String>,
        /// A mirror of GitHub release assets: REPO@TAG (repeatable).
        #[arg(long, value_name = "REPO@TAG")]
        mirror_github: Vec<String>,
    },
    /// Serve DIR over HTTP with range requests (a local files site for
    /// tests of streaming and downloads, spec 4.7.4 S-2; not for the
    /// public).
    Serve {
        dir: PathBuf,
        #[arg(long, default_value = "127.0.0.1:47880")]
        bind: String,
    },
    /// Compare the road graphs of two builds by stable edge ID (which
    /// roads and routes re-match after a rebuild, spec §4.4).
    Diff { old: PathBuf, new: PathBuf },
    /// Import high-resolution DTM tiles (spec §4.3): XYZ text (LGL DGM1)
    /// or GeoTIFF, block-averaged to --cell and written as one GeoTIFF per
    /// input into --out (existing outputs are kept), for `--dem`.
    DemImport {
        /// CRS of the inputs: utm32, lv95, epsg:CODE (GeoTIFFs: only when
        /// they do not name one).
        #[arg(long, value_parser = ocw_worldgen::crs::Crs::parse)]
        crs: ocw_worldgen::crs::Crs,
        /// Output cell size in metres (a multiple of the input's).
        #[arg(long, default_value_t = 2.0)]
        cell: f64,
        /// Tile size in metres: partial tiles are padded with voids to it.
        #[arg(long, default_value_t = 1000.0)]
        tile: f64,
        #[arg(long)]
        out: PathBuf,
        /// Input files (.xyz, .tif).
        files: Vec<PathBuf>,
    },
    /// Print the grid tiles (lower-left corner in km, `E_N`) that cover a
    /// latitude / longitude box, for scripted DTM downloads.
    DemTiles {
        #[arg(long, value_parser = ocw_worldgen::crs::Crs::parse)]
        crs: ocw_worldgen::crs::Crs,
        #[arg(long, value_parser = parse_bbox)]
        bbox: Region,
        /// Tile size in metres.
        #[arg(long, default_value_t = 1000.0)]
        size: f64,
        /// Lattice offset of the tile corners (east,north in metres; LGL's
        /// 2 km tiles start at odd kilometres east: 1000,0).
        #[arg(long, default_value = "0,0", value_parser = parse_xz)]
        phase: (f64, f64),
    },
    /// Print the imagery cells (lower-left corner in km, `E_N`) of a
    /// projected CRS that cover a package's tiles: what
    /// `scripts/fetch-imagery.sh` downloads (spec §14 Phase 8 T3).
    ImageryCells {
        #[arg(long)]
        world: PathBuf,
        #[arg(long, value_parser = ocw_worldgen::crs::Crs::parse)]
        crs: ocw_worldgen::crs::Crs,
        /// Cell size in metres.
        #[arg(long, default_value_t = 1000.0)]
        cell: f64,
        /// Extra margin around each tile (m).
        #[arg(long, default_value_t = 50.0)]
        margin: f64,
    },
    /// Region calibration (spec §14 Phase 8 T3): measure the regional
    /// palette, the roof colour of every building and the seasonal tint
    /// maps in the imagery of `scripts/fetch-imagery.sh` and store them in
    /// the package (sections PALT, ROOF, SEAS); the manifest is renewed
    /// with the imagery's notices.
    Calibrate {
        /// The package (rewritten in place unless --out is given).
        #[arg(long)]
        world: PathBuf,
        /// Imagery folder (e.g. data/pilot/imagery): one sub-folder with an
        /// index.json per source, orthophotos ranked by folder name.
        #[arg(long)]
        imagery: PathBuf,
        /// OSM extracts for `roof:colour` (it wins over the orthophoto).
        #[arg(long)]
        pbf: Vec<PathBuf>,
        /// Cells per tile side of the seasonal tint maps (50 = 20 m, 100 = 10 m).
        #[arg(long, default_value_t = 50)]
        season_cells: u32,
        /// Orthophoto corridor (section ORTC, spec §14 Phase 8 T7): half
        /// width beside the road edges in metres; 0 leaves it out.
        #[arg(long, default_value_t = ocw_world::ortho::HALF_WIDTH_M)]
        corridor: f32,
        /// Pixel size of the corridor (m; the orthophoto's own if coarser).
        #[arg(long, default_value_t = ocw_world::ortho::PIXEL_M)]
        corridor_pixel: f32,
        /// JPEG quality of the corridor chunks.
        #[arg(long, default_value_t = 80)]
        corridor_quality: u8,
        /// Forest folder of `scripts/fetch-forest.sh` (e.g.
        /// data/pilot/forest): the leaf type and tree cover density into
        /// the section FRST (spec §14 Phase 8 T3); the tree cells of OBST
        /// follow.
        #[arg(long)]
        forest: Option<PathBuf>,
        /// Cells per tile side of the forest cover (50 = 20 m).
        #[arg(long, default_value_t = ocw_world::forest::DEFAULT_CELLS)]
        forest_cells: u32,
        /// Write the calibrated package here instead.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
    },
    /// Static obstacles (spec §14 Phase 12 K3): the OSM barriers and posts
    /// near the roads and the tree cells into the section OBST of an
    /// existing package (the manifest is renewed); `package` writes it too.
    Obstacles {
        /// The package (rewritten in place unless --out is given).
        #[arg(long)]
        world: PathBuf,
        /// OSM extracts the package was built from.
        #[arg(long, required = true)]
        pbf: Vec<PathBuf>,
        /// Write the package here instead.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
    },
    /// Barriers outside the kerb (spec 4.8.10 W2c (5), R10): the fences,
    /// walls, hedges and guard rails of the section OBST of an existing
    /// package cut back where they run over a carriageway, kerb or
    /// sidewalk as both apps draw them (the manifest is renewed);
    /// `package` and `obstacles` cut them too.
    Barriers {
        /// The package (rewritten in place unless --out is given).
        #[arg(long)]
        world: PathBuf,
        /// Write the package here instead.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
    },
    /// Street lamps mapped in OSM (world look *Street lamps*): the
    /// `highway=street_lamp` nodes near the roads into the section OBST of
    /// an existing package (as points of the kind street lamp; the other
    /// obstacles and the trees are kept; the manifest is renewed). The apps
    /// place a lamp at each, beside its road; `package` and `obstacles`
    /// write them too.
    StreetLamps {
        /// The package (rewritten in place unless --out is given).
        #[arg(long)]
        world: PathBuf,
        /// OSM extracts the package was built from.
        #[arg(long, required = true)]
        pbf: Vec<PathBuf>,
        /// Write the package here instead.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
    },
    /// Shorelines from the OSM outlines (spec 4.6 *Water surfaces*,
    /// v6.58) for an existing package: the terrain along every lake,
    /// river and sea shore follows its signed distance to the outline, so
    /// the drawn shore is the outline and not the 10 m grid's staircase;
    /// the band's vertices get water levels; roads, junction surfaces and
    /// building sites keep their heights. Prints the shore's offset from
    /// the outline before and after; `package` does the same.
    Shores {
        /// The package (rewritten in place unless --out is given).
        #[arg(long)]
        world: PathBuf,
        /// OSM extracts the package was built from.
        #[arg(long, required = true)]
        pbf: Vec<PathBuf>,
        /// Write the package here instead.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
    },
    /// Phantom pylons (v6.58) for an existing package: the towers of
    /// dismantled power lines (`disused:power=line` and the like, and bare
    /// lines running alongside them) removed from the section OBST (the
    /// manifest is renewed); `package` and `obstacles` leave them out.
    Pylons {
        /// The package (rewritten in place unless --out is given).
        #[arg(long)]
        world: PathBuf,
        /// OSM extracts the package was built from.
        #[arg(long, required = true)]
        pbf: Vec<PathBuf>,
        /// Write the package here instead.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
    },
    /// Road traffic and aerodromes (spec 14 Phase 18, 18B / 18C, 18E T2):
    /// the traffic rules of every road graph edge (access, one-way,
    /// lanes, speed limits with the country's implied ones, parking,
    /// roundabouts), the signals and signs, bus stops and lines and car
    /// parks into the section TRFC, the aerodromes, runways, helipads and
    /// nearby airports into AERO, of an existing package (the manifest is
    /// renewed); `package` writes them too.
    Traffic {
        /// The package (rewritten in place unless --out is given).
        #[arg(long)]
        world: PathBuf,
        /// OSM extracts the package was built from.
        #[arg(long, required = true)]
        pbf: Vec<PathBuf>,
        /// Write the package here instead.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
    },
    /// Open traffic counts into the road traffic's demand (spec 14 Phase
    /// 18, 18E T11): the counting stations of counts files (written by
    /// `tools/traffic-counts/fetch_counts.py` from the open sources of
    /// 18D) matched to the road edges by position, road number and name,
    /// their annual average daily traffic against the class default as
    /// each edge's `flow` in TRFC, spread along the same road; the
    /// sources' attribution into the manifest. Only TRFC and the manifest
    /// change. Needs a package with TRFC (`world-builder traffic`).
    TrafficCounts {
        /// The package (rewritten in place unless --out is given).
        #[arg(long)]
        world: PathBuf,
        /// OSM extracts the package was built from (the roads' `ref`).
        #[arg(long, required = true)]
        pbf: Vec<PathBuf>,
        /// Counts files (`*.counts.csv`), one per source.
        #[arg(long, required = true)]
        counts: Vec<PathBuf>,
        /// Write the package here instead.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Stations farther than this from every motor road stay
        /// unmatched (m).
        #[arg(long, default_value_t = 40.0)]
        tolerance: f64,
        /// Draw the flow factors on the road map (SVG).
        #[arg(long)]
        svg: Option<PathBuf>,
        /// Write every station's match (TSV).
        #[arg(long)]
        report: Option<PathBuf>,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
    },
    /// Place names (spec §4.7, §14 Phase 16 16A): the OSM place=* nodes
    /// and areas (cities, towns, villages, hamlets, suburbs,
    /// neighbourhoods, localities, isolated dwellings) on the tiles into
    /// the section PLCE, and the peaks, mountain passes and viewpoints
    /// into LMRK, of an existing package (the manifest is renewed);
    /// `package` writes them too.
    Places {
        /// The package (rewritten in place unless --out is given).
        #[arg(long)]
        world: PathBuf,
        /// OSM extracts the package was built from.
        #[arg(long, required = true)]
        pbf: Vec<PathBuf>,
        /// Write the package here instead.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
    },
    /// Smooth junctions (spec §4.8.8 J2) for an existing package: no
    /// kinks across junctions for the through roads, the road profiles
    /// and strips reconciled with the junction surfaces, the terrain
    /// settled under them, and the sections JNCT (the junction rules and
    /// outlines) and RDGE (the edge of every strip); every other section
    /// as it was (the manifest is renewed). Since the joint height solve
    /// (spec 4.8.10 W3, Q2 (b): the roads are made once) it only measures
    /// what it would change; `--legacy` rewrites an old package as before.
    Junctions {
        /// The package (rewritten in place unless --out is given).
        #[arg(long)]
        world: PathBuf,
        /// Write the package here instead.
        #[arg(long)]
        out: Option<PathBuf>,
        /// OSM extracts for the mini-roundabouts (`highway=mini_roundabout`,
        /// section JMRB, spec 4.8.8 J3); without, the package's stay.
        #[arg(long)]
        pbf: Vec<PathBuf>,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
        /// Only the road surface plan (spec 4.8.10 W2): the junction
        /// sections made again from the package's graph as it is – every
        /// junction a surface –, the profiles, strips and terrain left as
        /// they are (measuring a published package with the plan: a test
        /// build, never published).
        #[arg(long)]
        plan_only: bool,
        /// With --plan-only: count the plan's surfaces, write nothing.
        #[arg(long)]
        report_only: bool,
        /// Rewrite the package (an old package built before the height
        /// solve; the post-step of 4.8.8 J2). Without it nothing is
        /// written: a package's road heights come from its build's height
        /// solve and no later step moves them (spec 4.8.10 Q2 (b)).
        #[arg(long)]
        legacy: bool,
    },
    /// Tunnels in the terrain (spec 4.3 *Tunnels and bridges in the
    /// terrain*, 4.8.1 `tunnel.*`): measures every tunnel of the package
    /// against the terrain (how much of its tube stands in the open, cover,
    /// sections bored / gallery / open) and the roads the terrain buries;
    /// with --out (or --in-place) shapes the terrain round the tunnels
    /// (mounds over shallow bored stretches, cut and fill under open
    /// stretches and galleries) and writes the package. Exits 2 when a
    /// bored stretch is still exposed (the build check), unless
    /// --report-only.
    Tunnels {
        #[arg(long)]
        world: PathBuf,
        /// Write the shaped package here.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Shape and rewrite --world itself.
        #[arg(long)]
        in_place: bool,
        /// The OSM extract(s): the `tunnel=*` values (building passages
        /// get no tube).
        #[arg(long)]
        pbf: Vec<PathBuf>,
        /// Report only, never fail.
        #[arg(long)]
        report_only: bool,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
    },
    /// The roads' OSM `layer` (section `RLYR`, spec 4.6 *Street lamps*,
    /// v9.10: what the lamp check's levels go by besides bridges and
    /// tunnels) for an existing package, read from its extract(s); a full
    /// build stores them by itself.
    RoadLayers {
        #[arg(long)]
        world: PathBuf,
        /// Write the package with the section here.
        #[arg(long)]
        out: PathBuf,
        /// The OSM extract(s) the package was built from.
        #[arg(long, required = true)]
        pbf: Vec<PathBuf>,
    },
    /// A light smoothing of the terrain off the roads (spec §4.8.8 Q7 (d),
    /// v5.52) for an existing package: every grid vertex towards the
    /// Gaussian mean of its neighbours within the radius, by at most the
    /// largest change; roads, junction surfaces, water and building sites
    /// keep their heights (the change fades in beside them) and the terrain
    /// is settled under the roads again; prints the change (max / mean).
    /// `package` does the same while cleaning. Every other section as it
    /// was (the manifest is renewed).
    SmoothTerrain {
        /// The package (rewritten in place unless --out is given).
        #[arg(long)]
        world: PathBuf,
        /// Write the package here instead.
        #[arg(long)]
        out: Option<PathBuf>,
        /// The kernel's radius (m; σ is half of it).
        #[arg(long, default_value_t = ocw_worldgen::terrain_smooth::RADIUS_M)]
        radius: f64,
        /// The largest change of a vertex (m).
        #[arg(long, default_value_t = ocw_worldgen::terrain_smooth::MAX_CHANGE_M)]
        max_change: f64,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
    },
    /// Fields, plantations and mapped trees (spec §14 Phase 8 T8): the OSM
    /// crops, vineyards, orchards, banana plantations, single trees and
    /// tree rows into the section VEGE of an existing package; the trees of
    /// OBST are renewed (the manifest too).
    Vegetation {
        /// The package (rewritten in place unless --out is given).
        #[arg(long)]
        world: PathBuf,
        /// OSM extracts the package was built from.
        #[arg(long, required = true)]
        pbf: Vec<PathBuf>,
        /// A measured crop map of `scripts/fetch-crops.sh` (index.json,
        /// crops.u8): the crops of fields OSM does not tag, and fields and
        /// plantations OSM does not map.
        #[arg(long)]
        crops: Option<PathBuf>,
        /// Write the package here instead.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
    },
    /// The road condition (spec §4.6 *Road damage*): OSM `smoothness`,
    /// `tracktype` and the `surface` value of every road into the section
    /// RCND of an existing package (the manifest is renewed); prints the
    /// road length per smoothness value (tagged vs estimated). `package`
    /// writes it too.
    Condition {
        /// The package (rewritten in place unless --out is given).
        #[arg(long)]
        world: PathBuf,
        /// OSM extracts the package was built from (without: only the
        /// report of what the package holds).
        #[arg(long)]
        pbf: Vec<PathBuf>,
        /// Write the package here instead.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
    },
    /// Forest type and density (spec §14 Phase 8 T3): the Copernicus HRL
    /// leaf type and tree cover density of `scripts/fetch-forest.sh` into
    /// the section FRST of an existing package, the tree cells of OBST
    /// renewed (the manifest too); `calibrate --forest` does the same.
    Forest {
        /// The package (rewritten in place unless --out is given).
        #[arg(long)]
        world: PathBuf,
        /// Forest folder (index.json, leaf-type.u8, density.u8).
        #[arg(long)]
        forest: PathBuf,
        /// Cells per tile side (50 = 20 m).
        #[arg(long, default_value_t = ocw_world::forest::DEFAULT_CELLS)]
        cells: u32,
        /// Write the package here instead.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Sign the renewed manifest with this signing key.
        #[arg(long, value_name = "KEY")]
        sign_key: Option<PathBuf>,
    },
    /// Compare the DTM grids (--dem) with SRTM (--hgt) on a lattice inside
    /// a box: where the DTM covers, how much they differ.
    DemDiff {
        #[command(flatten)]
        src: SourceArgs,
        #[arg(long, value_parser = parse_bbox)]
        bbox: Region,
        /// Lattice spacing in metres.
        #[arg(long, default_value_t = 100.0)]
        step: f64,
    },
    /// Diagnostics: every too-steep stretch of a region's solved roads
    /// (`.ocwroads`) with its own profile's and the raw elevation data's
    /// grade there, and the ways far from their ground (TSV).
    ProfileCauses {
        #[command(flatten)]
        src: SourceArgs,
        /// The region's solved roads.
        #[arg(long)]
        roads: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// Only the profiles (ground, own, solved) around this lat,lon.
        #[arg(long, value_parser = parse_latlon)]
        around: Option<(f64, f64)>,
        /// … within this many metres.
        #[arg(long, default_value_t = 60.0)]
        radius: f64,
    },
    /// Every rideable way steeper than 30 % as it is ridden, with its
    /// reason – the ground, a bridge or tunnel, a short street between two
    /// junctions, a step in the drawn surface (spec 4.3 *Steep roads are
    /// listed with their reason*) – as TSV. For a package or a region's
    /// solved roads (`.ocwroads`).
    SteepRoads {
        #[arg(long)]
        world: PathBuf,
        /// New TSV file. An existing file is never overwritten.
        #[arg(long)]
        out: PathBuf,
        /// Source GeoTIFF files or folders in descending priority.
        #[arg(long, required_unless_present_any = ["hgt", "no_dem"])]
        dem: Vec<PathBuf>,
        /// SRTM fallback files (.hgt).
        #[arg(long)]
        hgt: Vec<PathBuf>,
        /// Average the GeoTIFF grids to this cell size in metres.
        #[arg(long, requires = "dem", value_name = "M")]
        dem_cell: Option<f64>,
        /// Run without source elevation data and leave terrain grade unknown.
        #[arg(long, conflicts_with_all = ["dem", "hgt", "dem_cell"])]
        no_dem: bool,
    },
    /// Diagnostics: the OSM areas (land use, water, buildings) that contain
    /// a point and the waterways near it, with their land class.
    Areas {
        #[arg(long, default_value = "data/pilot/liechtenstein.osm.pbf")]
        pbf: PathBuf,
        /// The point as lat,lon.
        #[arg(long, value_parser = parse_latlon)]
        at: (f64, f64),
        /// Waterways within this many metres are listed.
        #[arg(long, default_value_t = 30.0)]
        radius: f64,
    },
    /// The area index of the region picker (spec 4.7.4, R-1): the
    /// countries, states and districts the built worlds hold, from OSM's
    /// administrative boundaries, with outlines, tiles, built shares and
    /// sizes, and the ready-made regions → DIR/areas.json(.deflate).
    AreasIndex {
        /// A built world (package; its manifest beside it gives the id,
        /// version and tile sizes). Repeatable.
        #[arg(long = "world", required = true)]
        worlds: Vec<PathBuf>,
        /// Boundary sources: `.osm.pbf` extracts and `.osm` XML files
        /// (e.g. the OSM API's `relation/ID/full`). Repeatable.
        #[arg(long = "osm", required = true)]
        osm: Vec<PathBuf>,
        /// The level table.
        #[arg(long, default_value = "assets/area-levels.toml")]
        levels: PathBuf,
        /// The world version the index describes (default: today,
        /// YYYY.MM.DD).
        #[arg(long)]
        version: Option<String>,
        /// The full-detail margin around an area, km.
        #[arg(long, default_value_t = 2.0)]
        margin_km: f64,
        /// Areas built less than this (km²) are not listed (a package's
        /// border buffer reaching into a neighbour).
        #[arg(long, default_value_t = 10.0)]
        min_built_km2: f64,
        /// Signing key file (from `keys new-signing`); unsigned without.
        #[arg(long, value_name = "KEY")]
        key: Option<PathBuf>,
        #[arg(long, default_value = "test-output/areas")]
        out: PathBuf,
        /// Only print the ids of incomplete boundary relations worth
        /// fetching whole (a country's border cut by its extract).
        #[arg(long)]
        list_incomplete: bool,
    },
    /// Validate a world package: where does the terrain show through roads?
    /// A region's solved roads (`.ocwroads`): their profiles' check only.
    Check {
        #[arg(long, default_value = "data/pilot/liechtenstein.ocwpkg")]
        world: PathBuf,
        /// A summit that must be in the package: lat,lon,metres. The
        /// highest terrain within 150 m must be within 50 m of it, else
        /// the check exits 1 (repeatable; spec §4.7 "Tile cover").
        #[arg(long, value_parser = parse_peak)]
        peak: Vec<(f64, f64, f64)>,
    },
    /// The global grid's files of UTM packages (spec 4.7.4 S-3a, migration
    /// step 3): a `.ocwtile` per 1 km tile and a `.ocwblock` per 16 x 16 km
    /// graph block on the zone's kilometre lines, and the version index
    /// `grid.json`, written into `--out` beside the packages (which stay).
    /// `--world DIR` rides from it. With `--measure`: only the graph blocks'
    /// count and sizes, also of a local-rule package (graph reprojected).
    ///
    /// A region built in pieces (spec 4.7.3 Q7 (C), pass 3): `--roads
    /// REGION.ocwroads --piece A.ocwpkg=S,W,N,E --piece B.ocwpkg=…` cuts the
    /// zone from the pieces, one at a time: each gives the tiles whose
    /// middle lies in its box (its margin tiles are dropped), the graph
    /// blocks are cut once from the roads file's graph and each block's
    /// places, traffic rules, stops and the like come from the piece that
    /// owns them – the files the whole region's package would give.
    Grid {
        /// UTM packages, one per zone (repeatable).
        #[arg(long, required_unless_present = "roads")]
        world: Vec<PathBuf>,
        #[arg(long, required_unless_present = "measure")]
        out: Option<PathBuf>,
        /// The version label in `grid.json`.
        #[arg(long, default_value = "test")]
        version: String,
        #[arg(long)]
        measure: bool,
        /// The region's solved roads file (`world-builder roads`) its
        /// --piece packages were built on.
        #[arg(long, requires = "piece", conflicts_with = "measure")]
        roads: Option<PathBuf>,
        /// A piece built with `package --roads FILE --bbox S,W,N,E`, with
        /// that box: PIECE.ocwpkg=S,W,N,E (repeatable; the boxes must not
        /// overlap).
        #[arg(long, requires = "roads", value_parser = grid_cmd::parse_piece)]
        piece: Vec<grid_cmd::PieceArg>,
        /// With --roads: the zone's package name (default: the roads
        /// file's).
        #[arg(long, requires = "roads")]
        name: Option<String>,
    },
    /// The signed root and block manifests of a version (spec 4.7.4 S-3c):
    /// reads `grid.json` and / or `lod.json` in DIR, writes one block
    /// manifest per 64 x 64 km square (`manifests/<sha256>.json`: the
    /// square's graph blocks, tiles and L1 / L2 tiles with their SHA-256)
    /// and `root.json` listing them, signed by --key (unsigned without:
    /// loads only with the unsigned switch). `--latest` points the grid's
    /// `latest` beside DIR at it (DIR's name is the version).
    GridRoot {
        /// The version's folder (with `grid.json` and / or `lod.json`).
        dir: PathBuf,
        /// Signing key file (from `keys new-signing`).
        #[arg(long, value_name = "KEY")]
        key: Option<PathBuf>,
        /// The version (default: DIR's folder name).
        #[arg(long)]
        version: Option<String>,
        /// Write `../latest` naming this version.
        #[arg(long)]
        latest: bool,
    },
    /// Adds the route list of every zone (spec 4.7.4 *The route list in
    /// the root*: name, slug, length, climb, start block, start and end,
    /// the edges' fingerprint) to the existing signed root of the version
    /// in DIR, read from its graph blocks, and signs the root again with
    /// --key – a version published before v9.97 gets the list without a
    /// rebuild. Its root SHA-256 changes (servers pinned to the old root
    /// keep riding it until they open the new).
    GridRoutes {
        /// The version's folder (with `root.json`, its block manifests and
        /// graph blocks).
        dir: PathBuf,
        /// Signing key file (from `keys new-signing`).
        #[arg(long, value_name = "KEY")]
        key: PathBuf,
        /// Write the new root here instead of DIR/root.json.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
    /// Adds the name index (spec 4.7.5 E4: the place and road names per
    /// 64 km square and level, for the globe's labels and for naming a
    /// picked start point) to the existing signed root of the version in
    /// DIR, read from its graph blocks and written to DIR/names/, and
    /// signs the root again with --key (unsigned without: a local test
    /// site). `grid-root` writes it with every new root; this adds it to a
    /// version signed before.
    GridNames {
        /// The version's folder (with `root.json`, its block manifests and
        /// graph blocks).
        dir: PathBuf,
        /// Signing key file (from `keys new-signing`).
        #[arg(long, value_name = "KEY")]
        key: Option<PathBuf>,
        /// Write the new root here instead of DIR/root.json.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
    /// The far view's L1 / L2 / L3 pyramid (spec 4.7.4 S-3b, Q12): L1 (4
    /// km, 100 m grid) from the worlds' level-0 tiles, L2 (16 km, 400 m)
    /// from 16 L1 tiles, L3 (64 km, 1.6 km) from 16 L2 tiles, and around
    /// the built area – out to --l1-km / --l2-km / --l3-km – from the DEM
    /// (SRTM .hgt folder) and ESA WorldCover (folder of its 3° GeoTIFF
    /// tiles); writes lod/… and lod.json into --out.
    Lod {
        /// Packages or grid folders (repeatable; none: --around only).
        #[arg(long)]
        world: Vec<PathBuf>,
        /// A folder of SRTM .hgt tiles.
        #[arg(long)]
        dem: Option<PathBuf>,
        /// A folder of ESA WorldCover tiles.
        #[arg(long)]
        cover: Option<PathBuf>,
        /// Also the far view around this point (lat,lon; repeatable).
        #[arg(long, value_parser = parse_latlon)]
        around: Vec<(f64, f64)>,
        /// The UTM zone ("32N"; default: the first world's).
        #[arg(long)]
        zone: Option<String>,
        #[arg(long, default_value_t = 30.0)]
        l1_km: f64,
        #[arg(long, default_value_t = 120.0)]
        l2_km: f64,
        /// L3 out to this distance (km; 0: none). The render distance's
        /// unlimited is 400 km (spec 4.7.4 Q12).
        #[arg(long, default_value_t = 400.0)]
        l3_km: f64,
        #[arg(long, default_value = "test")]
        version: String,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value_t = 8)]
        threads: usize,
        /// The incremental build (spec 4.7.4 S-3d): the previous version's
        /// folder; with --dirty-from only the dirty L1 tiles and the L2
        /// tiles above them are built again, the others are kept.
        #[arg(long, requires = "dirty_from")]
        update: Option<PathBuf>,
        /// The `grid-update --report` file naming the dirty L1 tiles.
        #[arg(long, requires = "update")]
        dirty_from: Option<PathBuf>,
    },
    /// The OSM changes between two builds (spec 4.7.4 S-3d): the changed
    /// objects from change files (--osc, e.g. Geofabrik's daily `.osc.gz`)
    /// or, without any, by comparing the two extracts object by object,
    /// with their old and new geometry from the extracts; writes them as
    /// JSON for `grid-update --changes`.
    OsmChanges {
        /// The extracts of the previous build (repeatable).
        #[arg(long, required = true)]
        old: Vec<PathBuf>,
        /// The extracts of the new build (repeatable).
        #[arg(long, required = true)]
        new: Vec<PathBuf>,
        /// OSM change files between them (repeatable).
        #[arg(long)]
        osc: Vec<PathBuf>,
        #[arg(long)]
        out: PathBuf,
    },
    /// A grid version built incrementally from the previous one (spec 4.7.4
    /// S-3d): the dirty tiles of the changes (within 1 km of a changed
    /// object, the touched through-roads, 200 m around their junctions) and
    /// their graph blocks are cut from the new build (--world); every other
    /// file is kept from --prev (linked), so it keeps its hash. --verify
    /// cuts the whole build too and compares (the determinism check):
    /// a kept file the full build changed is a miss of the rule, taken from
    /// the full build (--strict: an error).
    GridUpdate {
        /// The previous version's folder (`grid.json` and its files).
        #[arg(long)]
        prev: PathBuf,
        /// The previous build's package (its road graph for the rule).
        #[arg(long)]
        prev_world: Option<PathBuf>,
        /// The new build's UTM package.
        #[arg(long)]
        world: PathBuf,
        /// `osm-changes` output.
        #[arg(long)]
        changes: Option<PathBuf>,
        /// A builder change: every tile dirty.
        #[arg(long)]
        all: bool,
        /// A new DEM or imagery over this box (south,west,north,east;
        /// repeatable): its tiles are dirty.
        #[arg(long, value_parser = parse_bbox)]
        area: Vec<Region>,
        /// Kept for old scripts: every graph block is cut again anyway
        /// (`OCWBLK03`, spec 4.7.5 E1); a block whose bytes did not change
        /// keeps its file.
        #[arg(long, hide = true)]
        all_blocks: bool,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value = "test")]
        version: String,
        #[arg(long)]
        verify: bool,
        #[arg(long, requires = "verify")]
        strict: bool,
        /// The numbers and the dirty tiles as JSON.
        #[arg(long)]
        report: Option<PathBuf>,
        /// A map of the dirty tiles (SVG).
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// Two grid versions compared file by file (tiles, graph blocks,
    /// far-view tiles, manifests): what changed and what a rider on the
    /// first downloads to ride the second (spec 4.7.4 S-3d).
    GridCompare {
        a: PathBuf,
        b: PathBuf,
        #[arg(long)]
        json: Option<PathBuf>,
        /// Exit 1 if any file differs (the determinism check).
        #[arg(long)]
        expect_same: bool,
    },
    /// What a rider's first ride on a grid version downloads near a
    /// point (spec 4.7.4 Q11): the graph blocks within `--block-reach` of
    /// it (a corner of four blocks by default: the nearest block corner
    /// to the zone's middle), all the zone's blocks (what the apps fetch
    /// today), and the tiles within `--radius` of its tile (their
    /// streamed parts: record and details).
    GridFirstRide {
        dir: PathBuf,
        /// The point: easting,northing in km of the zone (default: the
        /// block corner nearest the middle of the zone's tiles).
        #[arg(long)]
        at: Option<String>,
        /// The tiles' ring around the point's tile (the apps' fetch ring).
        #[arg(long, default_value_t = 3)]
        radius: i32,
        /// Blocks whose square comes this close to the point (km).
        #[arg(long, default_value_t = 2.0)]
        block_reach: f64,
        #[arg(long)]
        zone: Option<String>,
        #[arg(long)]
        json: Option<PathBuf>,
    },
    /// No plant on a road (the world-building rule of 2026-11-28): every
    /// plant the package draws (tree grid, mapped trees and tree rows,
    /// plantation rows, field stands) against the drawn road surfaces
    /// (strips, graph edges, junction surfaces, bridges); lists the cases
    /// with their coordinates and exits 1 if there is any. `check`,
    /// `verify` and `publish` refuse such a package too.
    PlantsCheck {
        #[arg(long)]
        world: PathBuf,
        /// List this many cases.
        #[arg(long, default_value_t = 25)]
        list: usize,
        /// Only report (exit 0 with cases).
        #[arg(long)]
        report_only: bool,
        /// Also report street lamps and buildings on the road surfaces.
        #[arg(long)]
        others: bool,
    },
    /// How the parked cars stand (spec 14 Phase 18, 18B): every spot of
    /// the world placed as the game does and its tyres held against the
    /// drawn roads, verges and terrain; before and after the ground check,
    /// what moved and what is left out and why. Exits 1 if a tyre is more
    /// than 2 cm off the ground.
    ParkedCheck {
        #[arg(long)]
        world: PathBuf,
        /// List this many of the worst cars, before and after.
        #[arg(long, default_value_t = 10)]
        list: usize,
        /// Only report (exit 0 with cases).
        #[arg(long)]
        report_only: bool,
        /// Threads at most (1: the placing times as in the game).
        #[arg(long, default_value_t = 16)]
        threads: usize,
    },
    /// No wall, railing or pillar on a road surface (the world-building
    /// rule of 2026-12-20): every bridge structure (railings, truss sides,
    /// covered bridges' walls, abutments, piers, arches, towers) and the
    /// road dress's walls (lips, skirts, retaining walls) as drawn,
    /// against the drawn road surfaces (strips, junction surfaces,
    /// places); lists the cases with their coordinates and exits 1 if there
    /// is any. Also sweeps the clear profile of every way for anything else
    /// standing in it (terrain, rocks, buildings, posts, …; the rule of
    /// 2026-12-24). `check`, `verify` and `publish` refuse such a package
    /// too.
    WallsCheck {
        #[arg(long)]
        world: PathBuf,
        /// List this many cases (of each source).
        #[arg(long, default_value_t = 25)]
        list: usize,
        /// Only report (exit 0 with cases).
        #[arg(long)]
        report_only: bool,
        /// Also fail on the road dress's walls that have no room beside the
        /// road (pending, 4.8.6 Q2).
        #[arg(long)]
        strict: bool,
    },
    /// No fence in a fence (the world-building rule of 2026-12-24): no
    /// barrier – fence, wall, hedge, guard rail, gate – stands in or on
    /// another one, as the apps draw and hit them; exits 1 if one does.
    /// `walls-check`, `check`, `verify` and `publish` test it too.
    FencesCheck {
        #[arg(long)]
        world: PathBuf,
        /// List this many cases.
        #[arg(long, default_value_t = 25)]
        list: usize,
        /// Only report (exit 0 with cases).
        #[arg(long)]
        report_only: bool,
        /// Also list the places as stored (opened when read).
        #[arg(long)]
        stored: bool,
    },
    /// Roofs (spec 4.8): triangulates every building and part like the
    /// renderer and reports those whose roof area is off by more than 1 %
    /// of the footprint (report only; `check`, `verify` and `publish`
    /// print the same line).
    RoofsCheck {
        #[arg(long)]
        world: PathBuf,
        /// List this many cases.
        #[arg(long, default_value_t = 25)]
        list: usize,
        /// Print the rings of one building (`TILE_X,TILE_Z,INDEX`) instead.
        #[arg(long)]
        dump: Option<String>,
    },
    /// World lint (spec §4.8.1): steps and kinks in roads, floating and
    /// buried roads, junction steps, near-miss ends, rivers flowing uphill,
    /// tilted lakes, floating buildings, land-use slivers.
    Lint {
        #[arg(long, default_value = "data/pilot/liechtenstein.ocwpkg")]
        world: PathBuf,
        /// The OSM extract(s) the package was built from: adds the river
        /// and lake checks.
        #[arg(long)]
        pbf: Vec<PathBuf>,
        /// The other packages of the set this one joins (repeatable): the
        /// lint fails when they mix projections – the local rule and UTM
        /// (spec 4.7.3 KP; two UTM zones join since 4.7.4 S-3a).
        #[arg(long, value_name = "PKG")]
        set: Vec<PathBuf>,
    },
    /// The findings and the quality level of a package (spec 4.8.10 W1,
    /// Q4 (a)): writes `findings.jsonl` (every finding: class, place, size,
    /// road / junction with its OSM ways, the causing stage) and
    /// `quality.json` (the share of the road length free of quality
    /// findings per world and class, the safety counts, the acceptance at
    /// the world's `quality_min`, the golden set) into `--out`. Read-only.
    /// Exits 1 on a failing safety class or golden case (not with
    /// `--invariants report`).
    Quality {
        #[arg(long)]
        world: PathBuf,
        /// The folder for findings.jsonl and quality.json.
        #[arg(long)]
        out: PathBuf,
        /// The OSM extract(s): adds the river and lake checks.
        #[arg(long)]
        pbf: Vec<PathBuf>,
        /// The world's quality minimum (%; at least 80; default: the
        /// recipe's `quality_min`, else 80).
        #[arg(long)]
        quality_min: Option<f64>,
        /// The last published version's quality.json (the ratchet: no class
        /// below it).
        #[arg(long)]
        published: Option<PathBuf>,
        /// The golden set (worlds/golden.toml): its cases of this world.
        #[arg(long)]
        golden: Option<PathBuf>,
        /// The world's name in the golden set (default: the file stem).
        #[arg(long)]
        name: Option<String>,
        /// Also check every plant against the roads (I1; as plants-check).
        #[arg(long)]
        plants: bool,
        /// Also measure what storing every placed object in its tile
        /// would add (4.8.10 Q6 (b)).
        #[arg(long)]
        objects: bool,
        /// Skip the measure of holes in the drawn road surface (I14; a
        /// quick look only – a build always measures them).
        #[arg(long)]
        no_holes: bool,
        /// Skip the road rules' detectors (R1 – R10, I18 – I23; a quick
        /// look only – a build always measures them, W2c (7)).
        #[arg(long)]
        no_road_rules: bool,
        /// The package(s) of the neighbouring UTM zone(s): roads followed
        /// across the zone border (R4, `road.holes.zone_border`).
        #[arg(long)]
        across: Vec<PathBuf>,
    },
    /// The road rules R1 – R10 measured on a package as both apps draw it
    /// (spec 4.8.10 part 6, invariants I18 – I23 and I14 across UTM-zone
    /// borders; W2c (0) "count first"): every tile meshed by the
    /// renderer's own road and junction meshing with each triangle's owner,
    /// probed for roads on roads, steps at mouths and ends, kerbs and
    /// sidewalks on roads, open islands, outline spikes and notches,
    /// markings on other roads, cut crossings and barriers on roads. Prints
    /// the counts per class and the largest places. Report only (exits 0;
    /// the build and `quality` fail on the classes that are gates, W2c (7)).
    RoadRules {
        #[arg(long)]
        world: PathBuf,
        /// Only these tiles (`x,z;x,z…`).
        #[arg(long)]
        tiles: Option<String>,
        /// The package(s) of the neighbouring UTM zone(s) (R4). Packages
        /// or grid zones (`…/grid.json#31N`), like `--world`.
        #[arg(long)]
        across: Vec<PathBuf>,
        /// Write every place as CSV.
        #[arg(long)]
        csv: Option<PathBuf>,
        /// Print this many of the largest places per class.
        #[arg(long, default_value_t = 5)]
        top: usize,
        /// Exit 1 when one of these classes is found (`road.overlap,…`):
        /// the build driver runs it on the cut grid (spec 4.8.10 R3,
        /// v-next: what a rider streams, not only the pieces it is cut
        /// from).
        #[arg(long, value_delimiter = ',')]
        gate: Vec<String>,
    },
    /// Roads continuous across a UTM-zone border (spec 4.8.10 W2c (6),
    /// R4): every road crossing between the package and its neighbour in
    /// the other zone is laid on one shared seam line – the two cut ends
    /// at their middle and mean height, the end rows along the mean
    /// direction, both profiles, strips and the terrain under them blended
    /// over a ramp. Both packages are rewritten (manifests renewed); run it
    /// right after building them, before routes, `barriers` and `grid`.
    #[command(name = "zone-seams")]
    ZoneSeams {
        /// The package of one zone.
        #[arg(long)]
        world: PathBuf,
        /// The package of the neighbouring zone.
        #[arg(long)]
        across: PathBuf,
        /// Only report what would change.
        #[arg(long)]
        dry_run: bool,
        /// Also list the strips' points near each cut before (drawn and
        /// ridden height, latitude / longitude).
        #[arg(long)]
        verbose: bool,
    },
    /// Buildings on slopes (spec 4.8.11 (d)): the windows and doors of the
    /// houses as both apps draw them, and those under the drawn ground
    /// (`building.window_buried`, `building.door_buried`), and the plain
    /// bases taller than one storey and the plinth
    /// (`building.base_over_storey`); the target is zero, each fails the
    /// build. `--legacy` also counts the drawings before (one base up to
    /// the ground floor, and before 4.8.11) and the houses' triangles.
    #[command(name = "buildings-check")]
    BuildingsCheck {
        #[arg(long)]
        world: PathBuf,
        #[arg(long)]
        legacy: bool,
        /// List the buildings near this place (X,Z in metres): what set
        /// their ground floor, the ground and the base on every wall.
        #[arg(long, value_name = "X,Z", allow_hyphen_values = true)]
        near: Option<String>,
        /// How far round `--near` (m).
        #[arg(long, default_value_t = 60.0)]
        radius: f32,
        /// Print this many of the worst places.
        #[arg(long, default_value_t = 20)]
        top: usize,
    },
    /// Buildings standing in the roads (spec 4.8.13, report only): every
    /// building in a way's clear profile with the case of the rule it falls
    /// under – the road narrowed beside it, the building cut back, a canopy
    /// or passage over the road –, by how much, on which kind of way, and
    /// its OSM id. Writes `NAME-buildings.csv`, `NAME-roads.csv`,
    /// `NAME-summary.csv` and `NAME.md` into `--out`.
    #[command(name = "buildings-on-roads")]
    BuildingsOnRoads {
        #[arg(long)]
        world: PathBuf,
        /// The OSM extracts the world was built from (repeatable).
        #[arg(long, required = true)]
        pbf: Vec<PathBuf>,
        /// The world's name in the files.
        #[arg(long)]
        name: String,
        #[arg(long)]
        out: PathBuf,
        /// List this many of the hardest places.
        #[arg(long, default_value_t = 10)]
        top: usize,
    },
    /// The holes in a package's road surface as both apps draw it (spec
    /// 4.8.10 W2b (6), I14): every tile meshed by the renderer's own road
    /// and junction meshing and probed on a 0.25 m grid; prints the places
    /// (area, place, road) and the summary. Exits 1 if a place is larger
    /// than 0.25 m² (not with `--invariants report`). `--world` may be a
    /// zone of a grid version (`…/grid.json#32N`).
    Holes {
        #[arg(long)]
        world: PathBuf,
        /// Only the places the cut of ways lying on each other to one
        /// surface opened (4.8.10 R3): they alone are shown and fail.
        #[arg(long)]
        opened: bool,
        /// Only these tiles (`x,z;x,z…`).
        #[arg(long)]
        tiles: Option<String>,
        /// Write every place as CSV.
        #[arg(long)]
        csv: Option<PathBuf>,
        /// Print this many of the largest places.
        #[arg(long, default_value_t = 30)]
        top: usize,
    },
    /// How far a region's solved roads flatten the climbs of its elevation
    /// data (spec 4.3 *Gradient fidelity*): climbs and steep ramps against
    /// the raw DEM, what each step of the profile stage does and what a
    /// smaller smoothing radius on steep roads would give. Measures only;
    /// `scripts/gradient-check.sh` runs it and makes the tables.
    #[command(name = "gradient-check")]
    GradientCheck(gradient_cmd::Args),
    /// The light's geometry at places of streamed grid worlds (global
    /// illumination, spec 4.6): their column maps, what these cost, the
    /// reference light by path tracing and pictures of both.
    #[command(name = "light-places")]
    LightPlaces(light_cmd::Args),
    /// The steps between touching roads of a package (spec 4.8.10 W2c,
    /// junction heights): the pairs by what the build does with them, and
    /// with `--before` (a build with `OCW_JUNCTION_HEIGHTS=off`) the steps
    /// fixed, those left, and the ramps' length and added grade.
    #[command(name = "junction-steps")]
    JunctionSteps {
        #[arg(long)]
        world: PathBuf,
        /// The same sources built without the levelling.
        #[arg(long)]
        before: Option<PathBuf>,
        /// The OSM extracts (the ways' layers, the walls between roads).
        #[arg(long)]
        pbf: Vec<PathBuf>,
        /// List this many of the steps left and the steepest ramps.
        #[arg(long, default_value_t = 10)]
        list: usize,
    },
    /// The grouping of a package's carriageways into places (spec 4.8.10
    /// W2c (2b-1)) and their outlines (2b-2), report only: number of
    /// places, sizes, the largest, the pairs kept apart with the reason,
    /// the places cut at the limits, the outlines' holes, mouths and checks.
    #[command(name = "road-places")]
    RoadPlaces {
        #[arg(long)]
        world: PathBuf,
        /// Write every place and every pair kept apart as CSV.
        #[arg(long)]
        csv: Option<PathBuf>,
        /// Print this many of the largest places / pairs per reason.
        #[arg(long, default_value_t = 10)]
        top: usize,
        /// Fail if the plan and the grouping take longer (minutes).
        #[arg(long, default_value_t = 5.0)]
        max_minutes: f64,
        /// List the places within 60 m of this point (`x,z`).
        #[arg(long)]
        at: Option<String>,
        /// Write the places listed by `--at` with their outlines as JSON.
        #[arg(long)]
        json: Option<PathBuf>,
        /// Store the places with their solved surfaces in the package's
        /// JNCT (layout 6, spec 4.8.10 W2c (2b-3)) and write it here.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Build a route along the road graph (preferring main roads) and write
    /// it with its elevation and the surrounding terrain (ocw-route file).
    Route {
        #[command(flatten)]
        src: SourceArgs,
        /// Start as lat,lon (default: Vaduz).
        #[arg(long, default_value = "47.1395,9.5220", value_parser = parse_latlon)]
        from: (f64, f64),
        /// End as lat,lon (default: Malbun).
        #[arg(long, default_value = "47.1013,9.6094", value_parser = parse_latlon)]
        to: (f64, f64),
        #[arg(long, default_value = "Vaduz - Malbun")]
        name: String,
        /// Terrain margin around the route, in metres.
        #[arg(long, default_value_t = 1500.0)]
        margin: f64,
        #[arg(long, default_value = "data/pilot/vaduz-malbun.route")]
        out: PathBuf,
        /// Only the part of the --poly region inside this box, as for
        /// `package --bbox`: give the package's --bbox (and --origin), so
        /// the route file is in the package's metres with its road heights.
        #[arg(long, value_parser = parse_bbox)]
        bbox: Option<Region>,
        /// Projection origin (lat,lon), as for `package --origin`.
        #[arg(long, value_parser = parse_latlon)]
        origin: Option<(f64, f64)>,
        /// Map projection, as for `package --projection`.
        #[arg(long, default_value = "local", value_parser = ocw_worldgen::build::ProjectionChoice::parse)]
        projection: ocw_worldgen::build::ProjectionChoice,
        /// Skip the world cleaning passes, as for `package --no-clean`.
        #[arg(long)]
        no_clean: bool,
        /// Instead of an ocw-route file: add the route (by stable edge IDs)
        /// to this world package's routes (spec §2.7), on its road graph.
        #[arg(long, value_name = "PKG")]
        world: Option<PathBuf>,
        /// Take the name, start and end from this GPX file (a route of
        /// `routes/<world>/`, spec 2.7) instead of --name, --from, --to.
        #[arg(long, value_name = "FILE")]
        gpx: Option<PathBuf>,
    },
    /// Import a GPX track or route (spec §2.7): match it onto the package's
    /// road graph and store it in the package (section ROUT), optionally
    /// also as an `ocw-graph-route` file. Problems are reported.
    Gpx {
        /// The world package (version 2, with a road graph).
        #[arg(long, default_value = "data/pilot/liechtenstein.ocwpkg")]
        world: PathBuf,
        #[arg(long)]
        gpx: PathBuf,
        /// Route name (default: the GPX track's name, or the file name).
        #[arg(long)]
        name: Option<String>,
        /// Write the package here instead of updating --world.
        #[arg(long, value_name = "PKG")]
        out: Option<PathBuf>,
        /// Also write the route as a standalone `ocw-graph-route` file.
        #[arg(long, value_name = "PATH")]
        route_file: Option<PathBuf>,
        /// Only report, write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// A route library tree from the GPX files of a folder (spec 2.7 *The
    /// route library*, 4.7.1 *Routes*): OUT/<id>/<version>/route.gpx and
    /// OUT/routes.json, signed with --key (unsigned without). For local
    /// libraries and tests; an index already in OUT keeps its other routes.
    RouteIndex {
        /// The world id the next --gpx-dir's routes are ridden on
        /// (europe/liechtenstein), or `grid:PATH/root.json[#ZONE]` for a
        /// grid world's id (repeatable, each with its --gpx-dir).
        #[arg(long)]
        world: Vec<String>,
        /// The folder of GPX files (routes/<world>/), one per --world.
        #[arg(long, value_name = "DIR")]
        gpx_dir: Vec<PathBuf>,
        /// A grid version's root, PATH/root.json[#ZONE] (repeatable): the
        /// routes of its route list (spec 4.7.4 *The route list in the
        /// root*), each a GPX file made from its edges in the graph blocks
        /// beside the root, on the grid's world id.
        #[arg(long, value_name = "ROOT")]
        grid: Vec<String>,
        /// The library tree to write.
        #[arg(long, value_name = "DIR")]
        out: PathBuf,
        /// Signing key file (from `keys new-signing`).
        #[arg(long, value_name = "KEY")]
        key: Option<PathBuf>,
    },
    /// Write the package's routes (section ROUT) from the GPX files of a
    /// folder of this repository, `routes/<world>/*.gpx` (spec 2.7 *Routes
    /// come from GPX files*): each matched strictly onto the package's
    /// road graph, named by its GPX track name. The build fails (exit 1)
    /// on a route that no longer matches, naming the route, the file and
    /// the place; the package is then left as it was.
    GpxRoutes {
        #[arg(long, default_value = "data/pilot/liechtenstein.ocwpkg")]
        world: PathBuf,
        /// The folder of GPX files (one route per file).
        #[arg(long, value_name = "DIR")]
        dir: PathBuf,
        /// Only check, write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// List a package's routes and check them against its road graph; with
    /// --from, carry the routes of an older build over (by stable edge ID,
    /// re-matching the broken ones, spec §4.4).
    Routes {
        #[arg(long, default_value = "data/pilot/liechtenstein.ocwpkg")]
        world: PathBuf,
        /// An older build of the package whose routes are carried over.
        #[arg(long, value_name = "PKG")]
        from: Option<PathBuf>,
        /// Remove the route with this name.
        #[arg(long, value_name = "NAME")]
        remove: Option<String>,
        /// Write a GPX file of each route next to the package (for checking
        /// in other tools; GPX elevation from the road profile).
        #[arg(long)]
        export_gpx: bool,
        /// Write the GPX files into this folder instead (e.g. to start a
        /// world's `routes/<world>/`, spec 2.7).
        #[arg(long, value_name = "DIR")]
        export_dir: Option<PathBuf>,
    },
}

fn read_package(path: &std::path::Path) -> ocw_world::WorldPackage {
    let bytes = std::fs::read(path).unwrap_or_else(|e| {
        eprintln!("{}: {e}", path.display());
        std::process::exit(1);
    });
    ocw_world::WorldPackage::from_bytes(&bytes).unwrap_or_else(|e| {
        eprintln!("{}: {e}", path.display());
        std::process::exit(1);
    })
}

/// A world to check: a package file, or a streamed grid version by its
/// `root.json` or `grid.json` (spec 4.7.4), its tiles joined as the apps
/// stream them.
fn read_world(path: &std::path::Path) -> ocw_world::WorldPackage {
    if path.extension().is_none_or(|e| e != "json") {
        return read_package(path);
    }
    let cache = ocw_worldstore::WorldCache::new(std::env::temp_dir().join("ocw-no-cache"));
    let opts = ocw_worldstore::LoadOptions::new(Default::default(), cache);
    ocw_worldstore::load_world(&path.display().to_string(), &opts)
        .unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        })
        .package
}

fn write_package(pkg: &ocw_world::WorldPackage, path: &std::path::Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, pkg.to_bytes()).unwrap_or_else(|e| {
        eprintln!("{}: {e}", path.display());
        std::process::exit(1);
    });
    // Its manifest must list the new hash, or clients refuse the package.
    dist::refresh_manifest(path);
}

fn package_network(
    pkg: &ocw_world::WorldPackage,
    path: &std::path::Path,
) -> ocw_world::RoadNetwork {
    let graph = pkg.graph.clone().unwrap_or_else(|| {
        eprintln!(
            "{}: no road graph (rebuild it with `world-builder package`)",
            path.display()
        );
        std::process::exit(1);
    });
    ocw_world::RoadNetwork::new(graph)
        .with_package_name(pkg.name.clone())
        .with_package_junctions(pkg)
}

/// `world-builder gpx`: match a GPX file and store the route.
fn gpx(
    world: PathBuf,
    gpx: PathBuf,
    name: Option<String>,
    out: Option<PathBuf>,
    route_file: Option<PathBuf>,
    dry_run: bool,
) {
    let mut pkg = read_package(&world);
    let net = package_network(&pkg, &world);
    let text = std::fs::read_to_string(&gpx).unwrap_or_else(|e| {
        eprintln!("{}: {e}", gpx.display());
        std::process::exit(1);
    });
    let track = ocw_world::gpx::Gpx::parse(&text).unwrap_or_else(|e| {
        eprintln!("{}: {e}", gpx.display());
        std::process::exit(1);
    });
    let name = name.or_else(|| track.name.clone()).unwrap_or_else(|| {
        gpx.file_stem()
            .map_or("GPX".into(), |s| s.to_string_lossy().into_owned())
    });
    let (s, w, n, e) = track.bounds();
    println!(
        "{}: {} points in {} part(s), {:.2} km, {s:.4},{w:.4} - {n:.4},{e:.4}",
        gpx.display(),
        track.points.len(),
        track.parts().max(1),
        track.length_m() / 1000.0
    );
    let t = Instant::now();
    let report = ocw_world::matching::match_gpx(
        &net,
        &track,
        pkg.projection(),
        &name,
        &ocw_world::matching::MatchParams::default(),
    )
    .unwrap_or_else(|e| {
        eprintln!("{}: {e}", gpx.display());
        std::process::exit(1);
    });
    println!("{} ({:.2} s)", report.summary(), t.elapsed().as_secs_f64());
    let names: Vec<String> = route_streets(&net, &report.plan);
    println!("via: {}", names.join(" > "));
    if dry_run {
        return;
    }
    let stored = ocw_world::GraphRoute::from_plan(&report.plan, &net);
    if let Some(path) = &route_file {
        std::fs::write(path, stored.to_text(Some((&pkg.name, net.fingerprint()))))
            .expect("write route file");
        println!("route file: {}", path.display());
    }
    pkg.put_route(stored);
    let out = out.unwrap_or(world);
    write_package(&pkg, &out);
    println!(
        "package: {} ({} routes: {})",
        out.display(),
        pkg.routes.len(),
        pkg.routes
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
}

/// Street names along a route, without repeats.
fn route_streets(net: &ocw_world::RoadNetwork, plan: &ocw_world::RoutePlan) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for s in &plan.steps {
        if let ocw_world::Segment::Edge { edge, .. } = s
            && let Some(n) = &net.edge(*edge).name
            && v.last() != Some(n)
        {
            v.push(n.clone());
        }
    }
    v
}

/// Points (x, height, z) along a plan every `step_m` metres and at every
/// step's ends (the heights of the road profile, for GPX elevation).
fn plan_points_3d(
    plan: &ocw_world::RoutePlan,
    net: &ocw_world::RoadNetwork,
    step_m: f64,
) -> Vec<[f64; 3]> {
    let mut out: Vec<[f64; 3]> = Vec::new();
    for s in &plan.steps {
        let ocw_world::Segment::Edge { edge, from_m, to_m } = *s else {
            continue;
        };
        let g = net.geometry(edge);
        let n = ((to_m - from_m).abs() / step_m.max(0.5)).ceil().max(1.0) as usize;
        for k in 0..=n {
            let p = g.point_at(from_m + (to_m - from_m) * k as f64 / n as f64);
            if out
                .last()
                .is_none_or(|l| (l[0] - p[0]).hypot(l[2] - p[2]) > 0.01)
            {
                out.push([p[0], p[1], p[2]]);
            }
        }
    }
    out
}

/// `world-builder routes`: list, check, carry over, remove, export.
fn routes(
    world: PathBuf,
    from: Option<PathBuf>,
    remove: Option<String>,
    export_gpx: bool,
    export_dir: Option<PathBuf>,
) {
    let export_gpx = export_gpx || export_dir.is_some();
    let mut pkg = read_package(&world);
    let net = package_network(&pkg, &world);
    let mut changed = false;
    if let Some(old_path) = &from {
        let old_pkg = read_package(old_path);
        let old_net = package_network(&old_pkg, old_path);
        let mut broken = 0;
        for route in &old_pkg.routes {
            match ocw_world::matching::carry_over(
                route,
                &old_net,
                old_pkg.projection(),
                &net,
                pkg.projection(),
            ) {
                Ok(ocw_world::matching::CarriedOver::Kept(_)) => {
                    println!("{}: kept (all stable edge IDs fit)", route.name);
                    pkg.put_route(route.clone());
                }
                Ok(ocw_world::matching::CarriedOver::Rematched { why, report }) => {
                    println!(
                        "{}: BROKEN ({why}), re-matched: {}",
                        route.name,
                        report.summary()
                    );
                    pkg.put_route(ocw_world::GraphRoute::from_plan(&report.plan, &net));
                }
                Err(e) => {
                    broken += 1;
                    println!("{}: BROKEN, not carried over: {e}", route.name);
                }
            }
        }
        changed = true;
        if broken > 0 {
            eprintln!("{broken} route(s) could not be carried over; redo them (world-builder gpx)");
        }
    }
    if let Some(name) = &remove {
        let before = pkg.routes.len();
        pkg.routes.retain(|r| !r.name.eq_ignore_ascii_case(name));
        changed |= pkg.routes.len() != before;
        if pkg.routes.len() == before {
            eprintln!("no route {name:?}");
        }
    }
    let proj = pkg.projection();
    for route in &pkg.routes {
        match route.resolve(&net) {
            Ok(plan) => {
                println!(
                    "{}: {:.2} km, {} steps{}, ok - via {}",
                    route.name,
                    plan.length_m() / 1000.0,
                    plan.steps.len(),
                    if plan.is_loop { ", loop" } else { "" },
                    route_streets(&net, &plan).join(" > ")
                );
                if export_gpx {
                    let pts: Vec<ocw_world::gpx::GpxPoint> = plan_points_3d(&plan, &net, 10.0)
                        .into_iter()
                        .map(|p| {
                            let (lat, lon) = proj.unproject([p[0], p[2]]);
                            ocw_world::gpx::GpxPoint {
                                lat,
                                lon,
                                ele: Some(p[1]),
                            }
                        })
                        .collect();
                    let name = format!("{}.gpx", route.name.replace(['/', '\\', ' '], "_"));
                    let file = match &export_dir {
                        Some(d) => {
                            let _ = std::fs::create_dir_all(d);
                            d.join(name)
                        }
                        None => world.with_file_name(name),
                    };
                    std::fs::write(&file, ocw_world::gpx::Gpx::to_text(&route.name, &pts))
                        .expect("write gpx");
                    println!("  gpx: {}", file.display());
                }
            }
            Err(e) => println!("{}: BROKEN: {e}", route.name),
        }
    }
    if pkg.routes.is_empty() {
        println!("{}: no routes", world.display());
    }
    if changed {
        write_package(&pkg, &world);
        println!("package: {}", world.display());
    }
}

/// A GPX file of `routes/<world>/` read for the build, or the reason why
/// not.
fn read_route_gpx(path: &std::path::Path) -> Result<ocw_world::gpx::Gpx, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let gpx = ocw_world::gpx::Gpx::parse(&text)?;
    if gpx.points.len() < 2 {
        return Err("the GPX file has fewer than two points".into());
    }
    Ok(gpx)
}

/// `route --gpx FILE`: the name (the GPX track's, else the file name),
/// start and end of the route come from the GPX file.
fn gpx_ends(
    gpx: Option<&std::path::Path>,
    name: String,
    from: (f64, f64),
    to: (f64, f64),
) -> (String, (f64, f64), (f64, f64)) {
    let Some(path) = gpx else {
        return (name, from, to);
    };
    let g = read_route_gpx(path).unwrap_or_else(|e| {
        eprintln!("{}: {e}", path.display());
        std::process::exit(1);
    });
    let (a, b) = (g.points[0], g.points[g.points.len() - 1]);
    let name = g.name.clone().unwrap_or_else(|| {
        path.file_stem()
            .map_or("GPX route".into(), |s| s.to_string_lossy().into_owned())
    });
    (name, (a.lat, a.lon), (b.lat, b.lon))
}

/// The `.gpx` files of `dir`, sorted by name.
fn gpx_files_in(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| {
            eprintln!("{}: {e}", dir.display());
            std::process::exit(1);
        })
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("gpx")))
        .collect();
    files.sort();
    files
}

/// `world-builder gpx-routes --world PKG --dir routes/<world>`: the
/// package's routes from the repository's GPX files (spec 2.7 *Routes come
/// from GPX files*), matched strictly; any route that does not match fails
/// the build with its name, file and place, and nothing is written.
fn gpx_routes(world: &std::path::Path, dir: &std::path::Path, dry_run: bool) {
    let mut pkg = read_package(world);
    let net = package_network(&pkg, world);
    let proj = pkg.projection();
    let files = gpx_files_in(dir);
    if files.is_empty() {
        eprintln!(
            "error: {}: no GPX files (routes/<world>/*.gpx)",
            dir.display()
        );
        std::process::exit(1);
    }
    let mut routes: Vec<ocw_world::GraphRoute> = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    for file in &files {
        let gpx = match read_route_gpx(file) {
            Ok(g) => g,
            Err(e) => {
                failed.push(format!("{}: {e}", file.display()));
                continue;
            }
        };
        let name = gpx.name.clone().unwrap_or_else(|| {
            file.file_stem()
                .map_or("GPX route".into(), |s| s.to_string_lossy().into_owned())
        });
        if routes.iter().any(|r| r.name.eq_ignore_ascii_case(&name)) {
            failed.push(format!(
                "route {name:?} ({}): a second route of this name",
                file.display()
            ));
            continue;
        }
        let pts: Vec<[f64; 2]> = gpx
            .points
            .iter()
            .map(|p| proj.project(p.lat, p.lon))
            .collect();
        match ocw_world::matching::match_strict(
            &net,
            &pts,
            gpx.length_m(),
            &name,
            &ocw_world::matching::MatchParams::default(),
            &ocw_world::matching::StrictParams::default(),
        ) {
            Ok(report) => {
                println!(
                    "{name}: {:.2} km (GPX {:.2} km), {} steps, matched - via {}",
                    report.plan.length_m() / 1000.0,
                    report.gps_length_m / 1000.0,
                    report.plan.steps.len(),
                    route_streets(&net, &report.plan).join(" > ")
                );
                routes.push(ocw_world::GraphRoute::from_plan(&report.plan, &net));
            }
            Err(mismatches) => {
                for m in mismatches {
                    let place = m
                        .point
                        .and_then(|i| gpx.points.get(i).map(|p| (i, p)))
                        .map(|(i, p)| format!(" near {:.5},{:.5} (GPX point {i})", p.lat, p.lon))
                        .unwrap_or_default();
                    failed.push(format!(
                        "route {name:?} ({}) no longer matches {}{place}: {}",
                        file.display(),
                        pkg.name,
                        m.why
                    ));
                }
            }
        }
    }
    if !failed.is_empty() {
        for f in &failed {
            eprintln!("error: {f}");
        }
        eprintln!(
            "error: {} problem(s) with the routes of {}: fix the GPX files (or the world patches) and build again; {} is left unchanged",
            failed.len(),
            dir.display(),
            world.display()
        );
        std::process::exit(1);
    }
    let gone: Vec<&str> = pkg
        .routes
        .iter()
        .filter(|r| !routes.iter().any(|n| n.name == r.name))
        .map(|r| r.name.as_str())
        .collect();
    if !gone.is_empty() {
        println!(
            "routes not in {} removed: {}",
            dir.display(),
            gone.join(", ")
        );
    }
    if dry_run {
        println!("{} route(s) match (dry run, nothing written)", routes.len());
        return;
    }
    pkg.routes = routes;
    write_package(&pkg, world);
    println!(
        "package: {} ({} routes from {})",
        world.display(),
        pkg.routes.len(),
        dir.display()
    );
}

/// `world-builder route --world PKG`: the shortest path (preferring main
/// roads) between two points on the package's graph, stored as a route.
fn package_route(world: PathBuf, from: (f64, f64), to: (f64, f64), name: String) {
    let mut pkg = read_package(&world);
    let net = package_network(&pkg, &world);
    let proj = pkg.projection();
    let graph = net.graph();
    let (va, vb) = (
        graph
            .nearest_vertex(proj.project(from.0, from.1))
            .expect("graph"),
        graph
            .nearest_vertex(proj.project(to.0, to.1))
            .expect("graph"),
    );
    let Some(path) = graph.shortest_path(va, vb, ocw_worldgen::route::road_cost) else {
        eprintln!("no path between the two points");
        std::process::exit(1);
    };
    let steps: Vec<ocw_world::Segment> = path
        .iter()
        .map(|&(e, f)| ocw_world::Segment::whole(&net, e, f))
        .collect();
    let plan = ocw_world::RoutePlan::new(&net, name.clone(), steps, false).unwrap_or_else(|e| {
        eprintln!("{name}: {e}");
        std::process::exit(1);
    });
    println!(
        "{name}: {:.1} km, {} edges, via {}",
        plan.length_m() / 1000.0,
        plan.steps.len(),
        route_streets(&net, &plan).join(" > ")
    );
    pkg.put_route(ocw_world::GraphRoute::from_plan(&plan, &net));
    write_package(&pkg, &world);
    println!("package: {} ({} routes)", world.display(), pkg.routes.len());
}

#[derive(clap::Args)]
struct ManifestOpts {
    /// Package id, e.g. europe/liechtenstein (default: from the existing
    /// manifest, else from the name).
    #[arg(long)]
    id: Option<String>,
    /// Build number (default: the existing manifest's, +1 if the package changed).
    #[arg(long = "pkg-version", value_name = "N")]
    version: Option<u64>,
    /// Attribution of the elevation data, repeatable: `srtm`, `lgl-dgm1`,
    /// `swissalti3d`, `ign-mdt05` or a free notice (default: SRTM).
    #[arg(long, value_name = "TEXT")]
    dem_attribution: Vec<String>,
}

/// The source data of a build: OSM extracts, region boundary, elevation.
#[derive(clap::Args, Clone, Debug)]
struct SourceArgs {
    /// OSM PBF extract; repeat to merge neighbouring extracts of the same
    /// day (e.g. two Geofabrik Regierungsbezirke).
    #[arg(long, default_values = ["data/pilot/liechtenstein.osm.pbf"])]
    pbf: Vec<PathBuf>,
    /// Region boundary as an Osmosis/Geofabrik .poly file; repeat to join
    /// several.
    #[arg(long, default_values = ["data/pilot/liechtenstein.poly"])]
    poly: Vec<PathBuf>,
    /// SRTM elevation tiles (.hgt): the fallback outside the --dem grids.
    #[arg(long = "hgt", default_values = ["data/pilot/N47E009.hgt"])]
    hgt: Vec<PathBuf>,
    /// High-resolution DTM (spec §4.3): GeoTIFF tiles or folders of them
    /// (e.g. from `dem-import`); repeat, best first. Only tiles near the
    /// region are read.
    #[arg(long = "dem")]
    dem: Vec<PathBuf>,
    /// Average the --dem grids to this cell size (m) when loading, to save
    /// memory (default: as stored).
    #[arg(long, value_name = "M")]
    dem_cell: Option<f64>,
}

#[derive(Subcommand)]
enum EarthCmd {
    /// Merge a region's freshly signed version (a `grid-root` folder) into
    /// the earth folder: only its squares, their super-squares and the
    /// root are written (with the next earth version, signed by --key);
    /// the files its squares list are stored in EARTH/objects/ by content.
    /// One merge at a time (EARTH/.merge.lock). Runs on marge only
    /// (`scripts/earth-merge.sh`; `--anywhere` for tests and trials).
    Merge {
        /// The earth folder (created by the first merge).
        #[arg(long)]
        earth: PathBuf,
        /// The region's signed version folder (`root.json`, its manifests
        /// and files).
        #[arg(long)]
        region: PathBuf,
        /// The region's name ("black-forest-north").
        #[arg(long)]
        name: String,
        /// Signing key file (from `keys new-signing`); never printed.
        #[arg(long, value_name = "KEY")]
        key: Option<PathBuf>,
        /// The region's border contracts (the roads build's `--contracts
        /// DIR`): written into its square manifests.
        #[arg(long, value_name = "DIR")]
        contracts: Option<PathBuf>,
        /// The OSM extract's date for the `built` stamp ("2026-12-14").
        #[arg(long, default_value = "")]
        osm: String,
        /// The elevation sources for the `built` stamp.
        #[arg(long, default_value = "")]
        dem: String,
        /// Reference the region's square manifests byte for byte where no
        /// other region shares a square (no coverage, border vertices,
        /// `built` stamp or names: readable by apps up to 0.2.14).
        #[arg(long)]
        keep_manifests: bool,
        /// Do not store the listed files in EARTH/objects/.
        #[arg(long)]
        no_objects: bool,
        /// Wait this long for a merge that holds the lock (s; default 0:
        /// fail at once).
        #[arg(long, default_value_t = 0)]
        wait: u64,
        /// A lock older than this is stale and cleared (s).
        #[arg(long, default_value_t = 7200)]
        stale_after: u64,
        /// Run on another machine than marge (tests, trial folders); also
        /// allows an unsigned root without --key.
        #[arg(long)]
        anywhere: bool,
    },
    /// Check an earth folder: the root's signature, every super-square and
    /// square manifest by size and SHA-256 (with --objects every listed
    /// file too); exits 1 unless intact.
    Verify {
        dir: PathBuf,
        /// Also trust this root public key file (repeatable).
        #[arg(long, value_name = "FILE")]
        trust_root: Vec<PathBuf>,
        /// Accept an intact but unsigned / untrusted root.
        #[arg(long)]
        allow_unsigned: bool,
        /// Check every listed file in objects/ by size and SHA-256.
        #[arg(long)]
        objects: bool,
        /// Also compare with this region's version folder (repeatable; all
        /// the earth's regions): every block, tile, name file, route and
        /// far tile of each is in the earth, once, and nothing else.
        #[arg(long, value_name = "REGION_DIR")]
        against: Vec<PathBuf>,
    },
    /// Publish an earth folder (marge's, signed) to a files site's earth
    /// folder (spec 4.7.5 E4d): the versions the site lacks, only files
    /// not there yet, in the order objects, manifests, super-squares,
    /// versions/, then root.json and latest – a reader never sees a root
    /// whose files are missing. Never signs, never deletes. With --plan
    /// FILE (instead of --to) it writes that order as path lists (JSON)
    /// for a copy to another machine.
    Publish {
        /// The source earth folder.
        earth: PathBuf,
        /// The site's earth folder (e.g. …/www/files/worlds/earth).
        #[arg(long, value_name = "DIR", required_unless_present = "plan")]
        to: Option<PathBuf>,
        /// Write the plan (JSON) here instead of copying.
        #[arg(long, value_name = "FILE", conflicts_with = "dry_run")]
        plan: Option<PathBuf>,
        /// With --plan and no --to: only the versions after this one (the
        /// site's `latest`).
        #[arg(long, value_name = "VERSION")]
        after: Option<String>,
        /// Count what would be sent; write nothing.
        #[arg(long)]
        dry_run: bool,
        /// Also trust this root public key file (repeatable).
        #[arg(long, value_name = "FILE")]
        trust_root: Vec<PathBuf>,
        /// Accept intact but unsigned / untrusted roots (trial folders).
        #[arg(long)]
        allow_unsigned: bool,
    },
    /// Remove the files of an earth folder that no kept version names
    /// (spec 4.7.5 E4d). Kept: every versions/ file, and the files of the
    /// newest --keep-newest versions, those signed within --keep-days, the
    /// one latest and root.json name and each --keep VERSION. Files
    /// younger than --min-age-h are never removed. Lists only, unless
    /// --delete.
    Gc {
        dir: PathBuf,
        #[arg(long, default_value_t = 3)]
        keep_newest: usize,
        #[arg(long, default_value_t = 14)]
        keep_days: u64,
        /// A version rides or scheduled events pin (repeatable).
        #[arg(long, value_name = "VERSION")]
        keep: Vec<String>,
        #[arg(long, default_value_t = 24)]
        min_age_h: u64,
        /// Delete (default: list what would go).
        #[arg(long)]
        delete: bool,
        #[arg(long, value_name = "FILE")]
        trust_root: Vec<PathBuf>,
        #[arg(long)]
        allow_unsigned: bool,
    },
}

/// The check of `earth publish | gc`: the build's trust store and the
/// given root keys.
fn earth_check(
    trust_root: Vec<PathBuf>,
    allow_unsigned: bool,
) -> Result<earth_publish::Check, String> {
    ocw_worldstore::trust::TrustConfig {
        root_files: trust_root,
        ..ocw_worldstore::trust::TrustConfig::for_build()
    }
    .trust_store()
    .map(|trust| earth_publish::Check {
        trust,
        allow_unsigned,
    })
}

/// `world-builder earth publish`.
fn earth_publish_cmd(
    earth: &std::path::Path,
    to: Option<&std::path::Path>,
    plan: Option<&std::path::Path>,
    after: Option<&str>,
    dry_run: bool,
    check: &earth_publish::Check,
) -> Result<(), String> {
    if let Some(out) = plan {
        let after = after
            .map(|a| {
                ocw_world::grid::earth::EarthVersion::parse(a)
                    .ok_or_else(|| format!("--after {a}: not an earth version"))
            })
            .transpose()?;
        let p = earth_publish::plan(earth, to, after.as_ref(), check)?;
        std::fs::write(out, p.to_json()).map_err(|e| format!("{}: {e}", out.display()))?;
        println!(
            "earth publish plan: versions {} → {} ({} files)",
            if p.versions.is_empty() {
                "none".to_string()
            } else {
                p.versions.join(", ")
            },
            out.display(),
            p.phases.values().map(Vec::len).sum::<usize>()
        );
        return Ok(());
    }
    let to = to.ok_or("--to DIR or --plan FILE")?;
    let t0 = std::time::Instant::now();
    let r = earth_publish::publish(earth, to, check, dry_run, &mut |_| {})?;
    println!(
        "earth publish{} {} → {}: versions {}; written {:?} ({:.1} MB), {} already there by name; root.json and latest {}; {:.1} s",
        if dry_run { " (dry run)" } else { "" },
        earth.display(),
        to.display(),
        if r.versions.is_empty() {
            "none new".to_string()
        } else {
            r.versions.join(", ")
        },
        r.written,
        r.bytes_written as f64 / 1e6,
        r.had,
        match &r.root_moved_to {
            Some(v) => format!("moved to {v}"),
            None => "unchanged".to_string(),
        },
        t0.elapsed().as_secs_f64()
    );
    Ok(())
}

#[derive(Subcommand)]
enum KeysCmd {
    /// Create the root key pair (DIR/root.key, DIR/root.pub.json).
    InitRoot {
        #[arg(long)]
        name: String,
        /// Key directory (default: $OCW_KEY_DIR or ~/.config/ocw/keys).
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Your own key for worlds you edit and share (spec §4.7 *User keys*):
    /// a root of your own (DIR/user-root.key, DIR/user-root.pub.json) and a
    /// signing key (DIR/user.key) that puts the root's public key into
    /// every manifest it signs. Others trust it after comparing its
    /// fingerprint with you.
    InitUser {
        /// Your name as others see it (not verified: the fingerprint is).
        #[arg(long)]
        name: String,
        /// Key directory (default: $OCW_KEY_DIR or ~/.config/ocw/keys).
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Validity of the signing key in days.
        #[arg(long, default_value_t = 3650)]
        days: u32,
    },
    /// The fingerprint of a key: a .pub.json key file, a signing key file
    /// (its root), a package or a manifest signed by a user key.
    Fingerprint { file: PathBuf },
    /// Create a signing key certified by the root key.
    NewSigning {
        #[arg(long)]
        name: String,
        /// Root secret key (default: <key dir>/root.key).
        #[arg(long)]
        root: Option<PathBuf>,
        /// Validity in days.
        #[arg(long, default_value_t = 365)]
        days: u32,
        /// Output file (default: next to the root key, <name>.key).
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

impl ManifestOpts {
    fn args(&self, name: Option<String>) -> dist::ManifestArgs {
        dist::ManifestArgs {
            id: self.id.clone(),
            name,
            version: self.version,
            dem_attribution: self.dem_attribution.clone(),
            patches: None,
        }
    }
}

fn parse_xz(s: &str) -> Result<(f64, f64), String> {
    let (a, b) = s.split_once(',').ok_or("expected x,z")?;
    Ok((
        a.trim().parse().map_err(|e| format!("{e}"))?,
        b.trim().parse().map_err(|e| format!("{e}"))?,
    ))
}

fn parse_peak(s: &str) -> Result<(f64, f64, f64), String> {
    let (ll, h) = s.rsplit_once(',').ok_or("expected lat,lon,metres")?;
    let (lat, lon) = parse_latlon(ll)?;
    Ok((lat, lon, h.trim().parse().map_err(|e| format!("{h}: {e}"))?))
}

fn parse_latlon(s: &str) -> Result<(f64, f64), String> {
    let (a, b) = s.split_once(',').ok_or("expected lat,lon")?;
    let lat = a.trim().parse::<f64>().map_err(|e| e.to_string())?;
    let lon = b.trim().parse::<f64>().map_err(|e| e.to_string())?;
    if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
        Ok((lat, lon))
    } else {
        Err("latitude or longitude out of range".into())
    }
}

fn load_region(polys: &[PathBuf]) -> Region {
    let mut all = Polygon::default();
    for poly in polys {
        let text = std::fs::read_to_string(poly).unwrap_or_else(|e| {
            eprintln!("{}: {e} (or use --bbox)", poly.display());
            std::process::exit(1);
        });
        let p = Polygon::parse_poly(&text).unwrap_or_else(|e| {
            eprintln!("{}: {e}", poly.display());
            std::process::exit(1);
        });
        all.outer.extend(p.outer);
        all.holes.extend(p.holes);
    }
    Region::from_polygon(all)
}

/// How far around a region (degrees, about 5 km) OSM ways and DTM tiles
/// are kept when reading: the context roads, the margin tiles and the
/// feathering all lie within it.
const LOAD_MARGIN_DEG: f64 = 0.05;

/// The box around `r` that is read.
fn load_box(r: &Region) -> (f64, f64, f64, f64) {
    (
        r.min_lat - LOAD_MARGIN_DEG,
        r.min_lon - LOAD_MARGIN_DEG,
        r.max_lat + LOAD_MARGIN_DEG,
        r.max_lon + LOAD_MARGIN_DEG,
    )
}

/// The highway ways of the extracts (merged) that come near `near`.
fn read_osm(pbfs: &[PathBuf], near: &Region) -> OsmData {
    let t = Instant::now();
    let mut osm = stage("read PBF highways", || {
        OsmData::read_pbfs(pbfs).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    });
    let all = osm.ways.len();
    stage("retain near", || osm.retain_near(load_box(near)));
    // The ways' OSM layers for the plan check's crossings (spec 4.8.10 W2).
    ocw_worldgen::plan_check::keep_layers(Some(
        osm.ways
            .iter()
            .filter_map(|w| {
                let l = w.tag("layer")?.trim().parse::<i8>().ok()?;
                (l != 0).then_some((w.id, l))
            })
            .collect(),
    ));
    // The OSM walls, embankments and cliffs that keep touching roads at
    // their heights (W2c junction heights).
    if ocw_worldgen::junction_heights::enabled() {
        let walls = stage("read PBF walls", || {
            let mut all = Vec::new();
            for p in pbfs {
                match ocw_worldgen::junction_heights::read_walls(p, load_box(near)) {
                    Ok(w) => all.extend(w),
                    Err(e) => eprintln!("{}: {e}", p.display()),
                }
            }
            all
        });
        println!(
            "osm: {} walls, embankments and cliffs near the region",
            walls.len()
        );
        ocw_worldgen::junction_heights::keep_walls(walls);
    }
    println!(
        "osm: {} of {all} highway ways near the region from {} extract(s), {:.1} s",
        osm.ways.len(),
        pbfs.len(),
        t.elapsed().as_secs_f64()
    );
    osm
}

/// Reads one DTM GeoTIFF if it overlaps the box (lat/lon), averaged to
/// `cell` if given.
fn read_dem_tile(
    path: &std::path::Path,
    (s, w, n, e): (f64, f64, f64, f64),
    cell: Option<f64>,
) -> Result<Option<GridTile>, String> {
    let err = |e: ocw_worldgen::dem::DemError| format!("{}: {e}", path.display());
    let head = GridTile::peek_geotiff(path, None).map_err(err)?;
    let b = head.crs.bounds_of(s, w, n, e);
    let tb = head.bounds();
    if tb[2] < b[0] || tb[0] > b[2] || tb[3] < b[1] || tb[1] > b[3] {
        return Ok(None);
    }
    let mut tile = GridTile::read_geotiff(path, None).map_err(err)?;
    if let Some(c) = cell {
        let f = (c / tile.cell).round();
        if (f * tile.cell - c).abs() > 1e-6 || f < 1.0 {
            return Err(format!(
                "{}: --dem-cell {c} is not a multiple of its {} m",
                path.display(),
                tile.cell
            ));
        }
        tile = tile.resampled(f as usize).map_err(err)?;
    }
    Ok(Some(tile))
}

/// The GeoTIFF files of `--dem` (folders: their `.tif` files, sorted).
fn dem_files(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for p in paths {
        if p.is_dir() {
            let mut v: Vec<PathBuf> = std::fs::read_dir(p)
                .map(|d| d.flatten().map(|e| e.path()).collect())
                .unwrap_or_default();
            v.retain(|f| {
                f.extension().and_then(|x| x.to_str()).is_some_and(|x| {
                    x.eq_ignore_ascii_case("tif") || x.eq_ignore_ascii_case("tiff")
                })
            });
            v.sort();
            if v.is_empty() {
                eprintln!("{}: no GeoTIFF files", p.display());
            }
            files.extend(v);
        } else {
            files.push(p.clone());
        }
    }
    files
}

/// The elevation sources (spec §4.3): the `--dem` grids near the region
/// (read in parallel), SRTM as the fallback.
fn load_dem(src: &SourceArgs, near: &Region) -> Dem {
    load_dem_parked(src, near, None)
}

/// [`load_dem`] with the grid heights parked in a scratch file in `park`
/// while they are read (spec 4.7 *Build memory*): only a few files' tiles
/// are in memory at a time, never the whole box. [`park_dem`] then keeps
/// them parked with its cache, or takes them back when they fit.
fn load_dem_parked(src: &SourceArgs, near: &Region, park: Option<&std::path::Path>) -> Dem {
    let t = Instant::now();
    let mut dem = Dem::default();
    if let Some(dir) = park {
        let _ = std::fs::create_dir_all(dir);
        dem.park_while_reading(dir);
    }
    stage("SRTM tiles", || {
        for path in &src.hgt {
            match HgtTile::read(path) {
                Ok(tile) => dem.tiles.push(tile),
                Err(e) => eprintln!("{}: {e} (no elevation)", path.display()),
            }
        }
    });
    let files = dem_files(&src.dem);
    if files.is_empty() {
        return dem;
    }
    let bounds = load_box(near);
    let threads = ocw_worldgen::par::threads().min(12);
    let cell = src.dem_cell;
    // Files outside the region cost only their header: each thread takes
    // the next file (one sorted chunk per thread left most threads idle).
    // The files a few at a time when parking (each batch's tiles added in
    // the files' order before the next is read: the same layers as all at
    // once), else all at once.
    let batch = if park.is_some() {
        threads * 4
    } else {
        files.len().max(1)
    };
    stage_start("DTM GeoTIFF read + resample");
    let (mut outside, mut bad) = (0, 0);
    for part in files.chunks(batch) {
        let results: Vec<Result<Option<GridTile>, String>> =
            ocw_worldgen::par::map(part, threads, |f| read_dem_tile(f, bounds, cell));
        for r in results {
            match r {
                Ok(Some(tile)) => {
                    if let Err(e) = dem.add_grid(tile) {
                        eprintln!("dem: {e}");
                        bad += 1;
                    }
                }
                Ok(None) => outside += 1,
                Err(e) => {
                    eprintln!("{e}");
                    bad += 1;
                }
            }
        }
    }
    stage_end();
    stage_start("DTM layers");
    dem.finish();
    stage_end();
    for (i, l) in dem.grids.iter().enumerate() {
        println!(
            "dem layer {i}: {} tiles of {} x {} samples at {} m ({:?}), {:.0} MB",
            l.len(),
            l.nx,
            l.ny,
            l.cell,
            l.crs(),
            (l.len() * l.nx * l.ny * 4) as f64 / 1e6
        );
    }
    println!(
        "dem: {} GeoTIFF files, {outside} outside the region, {bad} unusable; SRTM fallback {} tiles; {:.1} s",
        files.len(),
        dem.tiles.len(),
        t.elapsed().as_secs_f64()
    );
    dem
}

/// The region of a package or route: the `--poly` region, narrowed to
/// `--bbox` (a part of it, spec §2.2.2), with the projection origin
/// (`--origin`, default the centre of the part). For a part also the wider
/// context region (CONTEXT_DEG beyond the box) whose roads shape the
/// profiles and the terrain near its border, so the neighbouring part,
/// built the same way, meets it without a step.
fn cut_region(
    polys: &[PathBuf],
    bbox: Option<Region>,
    origin: Option<(f64, f64)>,
    projection: ocw_worldgen::build::ProjectionChoice,
) -> (Region, Option<Region>) {
    let mut region = load_region(polys);
    let mut context = bbox.as_ref().map(|b| {
        region.clone().clipped_to(
            b.min_lat - CONTEXT_DEG,
            b.min_lon - CONTEXT_DEG,
            b.max_lat + CONTEXT_DEG,
            b.max_lon + CONTEXT_DEG,
        )
    });
    if let Some(b) = bbox {
        region = region.clipped_to(b.min_lat, b.min_lon, b.max_lat, b.max_lon);
        if region.min_lat >= region.max_lat || region.min_lon >= region.max_lon {
            eprintln!("--bbox does not overlap the --poly region");
            std::process::exit(1);
        }
    }
    region.origin = origin;
    region.kind = projection;
    if let Some(c) = context.as_mut() {
        c.origin = Some(region.origin());
        c.kind = projection;
    }
    println!("projection: {}", region.projection().describe());
    (region, context)
}

/// What the cleaning passes take from the OSM areas (spec §4.8).
struct AreaInputs {
    network: Option<ocw_worldgen::water::network::Network>,
    data: ocw_worldgen::areas::AreaData,
    areas: Vec<ocw_worldgen::landuse::Area>,
    /// The sea from the coastline (spec §4.6), kept out of `areas`: the
    /// bridge water test would bucket it over the whole region.
    sea: ocw_worldgen::landuse::Sea,
    lines: Vec<ocw_worldgen::landuse::WaterLine>,
    water: ocw_worldgen::water::WaterBodies,
    outlines: Vec<Vec<Vec<[f64; 2]>>>,
}

/// The sea's frame reaches this far beyond the region's box (the margin
/// tiles around its roads, spec §4.6).
const SEA_FRAME_MARGIN_M: f64 = 5000.0;

fn read_area_inputs(
    pbfs: &[PathBuf],
    near: &Region,
    proj: &ocw_world::geo::Projection,
    water_detail: bool,
) -> AreaInputs {
    // Each extract thinned as it is read (spec 4.7 *Build memory*), the
    // exact cut to the region after the merge.
    let (mut data, controls) = stage("read PBF areas", || {
        use ocw_worldgen::areas::AreaData;
        let inputs = if water_detail {
            AreaData::read_water_pbfs_near(pbfs, load_box(near))
        } else {
            AreaData::read_pbfs_near(pbfs, load_box(near)).map(|d| (d, Default::default()))
        };
        inputs.unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    });
    stage("retain near", || data.retain_near(load_box(near)));
    let (areas, lines) = stage("land-use areas", || {
        ocw_worldgen::landuse::extract(&data, proj)
    });
    // The sea: the coastline's islands cut out of the region's box plus
    // the margin tiles (spec §4.6).
    let (s, w, n, e) = load_box(near);
    let corners = [(s, w), (s, e), (n, w), (n, e)].map(|(la, lo)| proj.project(la, lo));
    let m = SEA_FRAME_MARGIN_M;
    let frame = [
        corners.iter().map(|c| c[0]).fold(f64::MAX, f64::min) - m,
        corners.iter().map(|c| c[1]).fold(f64::MAX, f64::min) - m,
        corners.iter().map(|c| c[0]).fold(f64::MIN, f64::max) + m,
        corners.iter().map(|c| c[1]).fold(f64::MIN, f64::max) + m,
    ];
    let sea = stage("sea", || ocw_worldgen::landuse::sea(&data, proj, frame));
    if sea.open > 0 {
        eprintln!(
            "warning: {} coastline pieces do not close in the package area: no sea (closing a coast along the frame is not done yet)",
            sea.open
        );
    }
    let water = stage("water bodies", || {
        ocw_worldgen::water::extract_water(&data, proj)
    });
    let outlines = stage("bridge outlines", || {
        ocw_worldgen::bridges::bridge_outlines(&data, proj)
    });
    let network = water_detail
        .then(|| ocw_worldgen::water::network::Network::from_areas(&data, &controls, proj));
    AreaInputs {
        network,
        data,
        areas,
        sea,
        lines,
        water,
        outlines,
    }
}

/// The tile cover of `package --tiles-near-roads / --land-tiles` (and of
/// `roads`).
fn tile_cover(tiles_near_roads: bool, land_tiles: bool) -> ocw_worldgen::package::TileCover {
    use ocw_worldgen::package::TileCover;
    if land_tiles {
        TileCover::NearRoadsAndLand
    } else if tiles_near_roads {
        TileCover::NearRoads
    } else {
        TileCover::Box
    }
}

/// The height solve's options for a package in `proj`: on a UTM frame the
/// blocks lie on the grid's absolute 16 km lines in their fixed order
/// (spec 4.7.3 Q7 (C)), so the roads pass of a region and any part of it
/// cut the blocks alike; on the local rule they are counted from the
/// graph's south-west corner as before.
fn solve_options(proj: &ocw_world::geo::Projection) -> ocw_worldgen::surface_solve::Options {
    use ocw_worldgen::surface_solve as ss;
    ss::Options {
        anchor: match proj {
            ocw_world::geo::Projection::Utm(f) => Some(ss::grid_anchor(f)),
            ocw_world::geo::Projection::Local(_) => None,
        },
        threads: SOLVE_THREADS.load(std::sync::atomic::Ordering::Relaxed),
        order: match SOLVE_ORDER.get() {
            Some(SolveOrderArg::Sequential) => ss::SolveOrder::Sequential,
            _ => ss::SolveOrder::Checkerboard,
        },
        mem_budget: SOLVE_MEM.load(std::sync::atomic::Ordering::Relaxed),
        ..ss::Options::default()
    }
}

/// A road graph with its profiles and, when cleaning (spec §4.8), its
/// cleaned centrelines, snapped ends, eased junction mouths, vertical
/// curves and detected bridge spans (with straight decks).
fn prepared_graph(
    osm: &OsmData,
    dem: &Dem,
    region: &Region,
    proj: &ocw_world::geo::Projection,
    clean: Option<&ocw_worldgen::bridges::WaterTest>,
    log: bool,
    mut patching: Option<&mut Patching>,
) -> Profiled {
    use ocw_worldgen::clean;
    let mut portals = ocw_worldgen::junction_heights::SharedPortals::default();
    let (mut graph, stats) = stage("build graph", || {
        let out = build_road_graph_with(osm, region, |g| {
            if let Some(p) = patching.as_deref_mut() {
                p.on_raw_graph(g);
            }
        });
        stage_note("edges", out.0.edges.len());
        stage_note("vertices", out.0.vertices.len());
        out
    });
    let mut snaps = Vec::new();
    if clean.is_some() {
        let h = stage("clean polylines", || clean::clean_polylines(&mut graph));
        let (s, hs) = stage("snap near misses", || clean::snap_near_misses(&mut graph));
        snaps = s;
        if log {
            println!(
                "clean: {} duplicate nodes and {} spikes removed, {} road ends snapped (up to {:.1} m)",
                h.duplicates_removed, h.spikes_removed, hs.ends_snapped, hs.max_snap_m
            );
        }
    }
    stage("profiles", || {
        add_profiles(&mut graph, dem, proj);
        // The DEM samples taken: one per profile sample.
        stage_note("samples", graph.edges.iter().map(|e| e.profile.len()).sum());
    });
    // The block-local roads (spec 4.7.5 E1): the cut at the 8 km block
    // lines planned here and made after the height solve, which sees the
    // roads uncut (Q3 (b)).
    let local = if log && clean.is_some() && heights() == Heights::Solve {
        road_blocks_cmd::plan(&mut graph, proj)
    } else {
        None
    };
    // The invariants after each road-height stage (spec 4.8.10 W1): I5
    // with the stage that wrote a profile last; the build's own graph only.
    let check = |what: &'static str, g: &ocw_world::graph::RoadGraph| {
        if log {
            trace_ways(what, g);
            // Timed on its own: the invariant checks are part of the pass.
            stage(&format!("check after {what}"), || {
                quality_cmd::graph_stage(what, g)
            });
        }
    };
    check("profiles", &graph);
    let mut spans = Vec::new();
    if let Some(water) = clean
        && heights() == Heights::Solve
    {
        let ground = |p: [f64; 2]| {
            let (lat, lon) = proj.unproject(p);
            dem.elevation(lat, lon)
        };
        // The joint height solve (spec 4.8.10 B3, W3): the bridge decks
        // found on the roads' own profiles, the snapped ends, the patch's
        // height points and the junction surfaces' plan are its inputs;
        // every road and junction height comes out of it at once, and
        // nothing writes one afterwards (Q2 (b)).
        spans = stage("bridge detection", || {
            ocw_worldgen::bridges::detect_spans(&graph, water, &ground)
        });
        let points = match patching {
            Some(p) => {
                let t = stage("patch: height points (reference)", || {
                    p.on_profiles(&mut graph, proj)
                });
                check("patch: height points (reference)", &graph);
                t
            }
            None => Vec::new(),
        };
        let plan = stage("junction surfaces (plan)", || {
            let plan = ocw_worldgen::surface_plan::of_graph(&graph);
            stage_note("junction surfaces", plan.junctions.len());
            plan
        });
        // The junction sections after the solve keep the plan's surfaces
        // where the solve laid their arms (spec 4.8.10 W2 → W3).
        ocw_worldgen::junctions::keep_plan_vertices(&graph, Some(&plan));
        use ocw_worldgen::surface_solve as ss;
        let ties: Vec<ss::Tie> = snaps
            .iter()
            .map(|s| ss::Tie {
                vertex: s.vertex.0,
                onto: s.onto,
                along: s.along,
            })
            .collect();
        let decks: Vec<ss::Deck> = spans
            .iter()
            .map(|s| ss::Deck {
                edge: s.edge,
                from_m: s.from_m,
                to_m: s.to_m,
            })
            .collect();
        let targets: Vec<ss::Target> = points
            .iter()
            .map(|&(edge, arc, height)| ss::Target { edge, arc, height })
            .collect();
        // The clearance at grade-separated crossings (I8; W2b (4), Q8 (c)):
        // separated by bridge, tunnel or the extracts' OSM layers; the
        // lower way's `maxheight`, else 4.5 / 3.0 / 2.5 m by its class.
        let clearances = stage("crossings: clearance rows", || {
            let cs = ocw_worldgen::plan_check::plan_crossings(&graph);
            let headroom = ocw_worldgen::clearance::of_osm(&graph, osm);
            ocw_worldgen::clearance::rows(&graph, &cs, &headroom)
        });
        if log {
            let by = |lo: f64, hi: f64| {
                clearances
                    .iter()
                    .filter(|c| {
                        let h =
                            c.min_m - ocw_worldgen::clearance::structure_depth_m(&graph, c.upper.0);
                        h > lo && h <= hi
                    })
                    .count()
            };
            println!(
                "crossings: {} grade-separated with the lower way's headroom and the upper structure \
                 (headroom up to 2.5 m: {}, 2.5 – 3.0 m: {}, 3.0 – 4.5 m: {}, over 4.5 m: {})",
                clearances.len(),
                by(0.0, 2.5 + 1e-9),
                by(2.5 + 1e-9, 3.0 + 1e-9),
                by(3.0 + 1e-9, 4.5 + 1e-9),
                by(4.5 + 1e-9, f64::INFINITY),
            );
        }
        // OSM's incline on bridges, tunnels and the ramps joining them: a
        // ramp mapped as falling from a deck is never solved climbing.
        let inclines = stage("inclines", || {
            ocw_worldgen::inclines::checked_of_osm(&graph, osm, |la, lo| proj.project(la, lo))
        });
        let (inclines, doubted) = inclines;
        if log {
            println!(
                "inclines: {} edge(s) on or at bridges and tunnels held to their OSM incline",
                inclines.len()
            );
            for (r, m) in &doubted {
                let e = &graph.edges[r.edge];
                let (lat, lon) = proj.unproject(e.points[0]);
                println!(
                    "  incline left out, the terrain runs {m:.0} m against it: w{} {:?} edge {}, {lat:.5},{lon:.5}",
                    e.osm_way, e.class, r.edge
                );
            }
        }
        // Touching roads at one height (W2c junction heights): the solve
        // without them (the base), the touching pairs on its heights and the
        // solve again with their rows, bounded by the base (no road moved
        // over 2 m, none steeper than its class grade + 1 % by the rows).
        let inputs = ss::Inputs {
            plan: Some(&plan),
            decks: &decks,
            ties: &ties,
            targets: &targets,
            clearances: &clearances,
            inclines: &inclines,
            levels: &[],
            base: None,
            local: local.as_ref().map(|l| &l.input),
        };
        let st = if ocw_worldgen::junction_heights::enabled() {
            use ocw_worldgen::junction_heights as jh;
            let layers: std::collections::HashMap<i64, i8> = osm
                .ways
                .iter()
                .filter_map(|w| {
                    let l = w.tag("layer")?.trim().parse::<i8>().ok()?;
                    (l != 0).then_some((w.id, l))
                })
                .collect();
            let walls = jh::kept_walls(|la, lo| proj.project(la, lo));
            let osm_way: Vec<i64> = graph.edges.iter().map(|e| e.osm_way).collect();
            let out = stage(ss::STAGE, || {
                jh::solve(
                    &mut graph,
                    &inputs,
                    &solve_options(proj),
                    |e| layers.get(&osm_way[e]).copied().unwrap_or(0),
                    &walls,
                    &ground,
                )
            });
            if log {
                let c = jh::counts(&out.pairs);
                println!(
                    "junction heights: {} touching pairs, {} with a step over {} m after the solve without them ({}); {} levelled by {} rows ({} of them over {} m on level ground; {} OSM wall lines); base {:.1} s",
                    c.pairs,
                    c.steps,
                    jh::STEP_M,
                    c.by.iter()
                        .map(|(k, n)| format!("{k} {n}"))
                        .collect::<Vec<_>>()
                        .join(", "),
                    out.pairs
                        .iter()
                        .filter(|p| p.verdict() == jh::Verdict::Level)
                        .count(),
                    out.rows,
                    out.level_ground,
                    jh::MAX_STEP_M,
                    walls.len(),
                    out.base.seconds,
                );
                println!(
                    "junction heights bound: roads moved over {} m from the base {} (largest {:.2} m), roads steeper than their class grade + 1 % by the rows {}; pairs to level still over {} m {} (over 0.5 m {})",
                    jh::MAX_STEP_M,
                    out.moved_over,
                    out.moved_max_m,
                    out.steeper,
                    jh::STEP_M,
                    out.left,
                    out.left_over_half,
                );
            }
            portals = jh::SharedPortals::from_pairs(&graph, &out.pairs);
            out.stats
        } else {
            stage(ss::STAGE, || {
                ss::surface_solve(&mut graph, &inputs, &solve_options(proj))
            })
        };
        if log {
            print_solve(&st, &graph, proj);
        }
        // Crossings without a junction (2026-12-21; spec 4.8.6 *Rule:
        // crossings without a junction*): the smaller way dipped under in
        // the solve; the upper road crosses the opening on a short deck
        // (a detected span, drawn by the bridge code), and what could not
        // reach its headroom is listed (`crossing.short`).
        let dips = stage("crossings: underpass decks", || {
            ocw_worldgen::underpass::plan(&graph, osm, &ground)
        });
        if log {
            println!("{}", dips.summary());
            for s in &dips.list {
                let (lat, lon) = proj.unproject(s.at);
                let (u, l) = (&graph.edges[s.upper], &graph.edges[s.lower]);
                println!(
                    "  dip {lat:.6},{lon:.6} (x {:.1} z {:.1}): way {} {:?} under way {} {:?}{}, {:.2} m apart",
                    s.at[0],
                    s.at[1],
                    l.osm_way,
                    l.class,
                    u.osm_way,
                    u.class,
                    u.name.as_deref().map_or(String::new(), |n| format!(" {n}")),
                    s.gap_m
                );
            }
            for s in dips.short.iter().take(20) {
                let (lat, lon) = proj.unproject(s.at);
                let (u, l) = (&graph.edges[s.upper], &graph.edges[s.lower]);
                println!(
                    "  crossing.short x {:.1} z {:.1} ({lat:.6},{lon:.6}): way {} under way {}: {:.2} m apart, {:.2} m needed",
                    s.at[0], s.at[1], l.osm_way, u.osm_way, s.separation_m, s.required_m
                );
            }
        }
        spans.extend(
            dips.spans
                .iter()
                .map(|&(edge, from_m, to_m)| ocw_worldgen::bridges::Span {
                    edge,
                    from_m,
                    to_m,
                    source: ocw_world::bridges::BridgeSource::Gap,
                }),
        );
        // The solved roads cut at the block lines: part of the solve's
        // output (the pieces take its heights).
        if let Some(l) = &local {
            stage("block cut (local roads)", || {
                road_blocks_cmd::finish(l, &mut graph, &st, &mut spans)
            });
        }
        check(ss::STAGE, &graph);
        stage("check: roads at their terrain", || {
            check_terrain(&graph, &spans, proj, &ground)
        });
        if log {
            stage("check: heights solved", quality_cmd::heights_solved);
        }
        return Profiled {
            graph,
            stats,
            spans,
            portals,
            context: None,
        };
    }
    if let Some(water) = clean {
        let (tied, mouths, curves) = stage("tie ends, junction mouths, vertical curves", || {
            let tied = clean::tie_snapped_heights(&mut graph, &snaps);
            // The junction surfaces' blends replace the easing where there
            // is a patch (spec §4.8.8 J2).
            let patched = ocw_worldgen::junctions::patched_vertices(&graph);
            (
                tied,
                clean::ease_junction_mouths_except(&mut graph, &patched),
                clean::limit_vertical_curvature(&mut graph),
            )
        });
        check("tie ends, junction mouths, vertical curves", &graph);
        let ground = |p: [f64; 2]| {
            let (lat, lon) = proj.unproject(p);
            dem.elevation(lat, lon)
        };
        spans = stage("bridge detection", || {
            ocw_worldgen::bridges::detect_spans(&graph, water, &ground)
        });
        let planned = stage("bridge decks", || {
            ocw_worldgen::bridges::plan_span_profiles(&mut graph, &spans)
        });
        check("bridge decks", &graph);
        if log {
            use ocw_world::bridges::BridgeSource;
            let count = |src| spans.iter().filter(|s| s.source == src).count();
            println!(
                "clean: {tied} snapped ends tied in height, {mouths} junction mouths eased, {curves} profile samples rounded; detected bridges: {} over water, {} over gaps, {} in bridge outlines ({planned} deck samples planned)",
                count(BridgeSource::Water),
                count(BridgeSource::Gap),
                count(BridgeSource::Outline)
            );
        }
        // Smooth junctions (spec §4.8.8 J2): no kinks across junctions for
        // the through roads, the profiles reconciled with the junction
        // surfaces (the planned bridge decks kept).
        let (kinks, rs) = stage("junction surfaces", || {
            let kinks = ocw_worldgen::junctions::smooth_through_kinks(&mut graph);
            let keep = |e: usize, s: f64| {
                !spans
                    .iter()
                    .any(|sp| sp.edge == e && s >= sp.from_m - 1.0 && s <= sp.to_m + 1.0)
            };
            (
                kinks,
                ocw_worldgen::junctions::reconcile_profiles(&mut graph, &keep),
            )
        });
        check("junction surfaces", &graph);
        if log {
            print_reconcile(kinks, &rs);
        }
    }
    // Height points last: the patch has the final say on the road heights,
    // and the terrain is conformed to them afterwards (spec §4.3).
    if let Some(p) = patching {
        stage("patch: road heights", || p.on_profiles(&mut graph, proj));
        check("patch: road heights", &graph);
    }
    Profiled {
        graph,
        stats,
        spans,
        portals,
        context: None,
    }
}

/// A road graph and its cleaning results ([`profiled_graph`]).
struct Profiled {
    portals: ocw_worldgen::junction_heights::SharedPortals,
    graph: ocw_world::graph::RoadGraph,
    stats: ocw_worldgen::build::BuildStats,
    spans: Vec<ocw_worldgen::bridges::Span>,
    /// For a `--bbox` part: the context graph and its spans.
    context: Option<(
        ocw_world::graph::RoadGraph,
        Vec<ocw_worldgen::bridges::Span>,
    )>,
}

impl Profiled {
    /// The graph the terrain is conformed to and its bridge spans.
    fn terrain(&self) -> (&ocw_world::graph::RoadGraph, Vec<(usize, f64, f64)>) {
        let (g, spans) = match &self.context {
            Some((g, s)) => (g, s),
            None => (&self.graph, &self.spans),
        };
        (
            g,
            spans.iter().map(|s| (s.edge, s.from_m, s.to_m)).collect(),
        )
    }
}

/// The road graph of a region with its elevation profiles; for a `--bbox`
/// part the profiles come from the context roads around it (the context
/// graph is returned for the terrain), exactly as the package is built, so
/// a route file cut from the same part has the package's road heights.
/// `clean`: the world cleaning (spec §4.8) with its water test.
fn profiled_graph(
    osm: &OsmData,
    dem: &Dem,
    region: &Region,
    context: Option<Region>,
    clean: Option<&ocw_worldgen::bridges::WaterTest>,
    mut patching: Option<&mut Patching>,
) -> Profiled {
    let proj = region.projection();
    let Profiled {
        mut graph,
        stats,
        spans,
        portals,
        ..
    } = stage("region graph", || {
        prepared_graph(
            osm,
            dem,
            region,
            &proj,
            clean,
            true,
            patching.as_deref_mut(),
        )
    });
    let context = context.map(|c| {
        let Profiled { graph: g, spans: cspans, .. } = stage("context graph", || {
            prepared_graph(osm, dem, &c, &proj, clean, false, patching)
        });
        let kept = stage("transfer profiles", || {
            ocw_worldgen::profile::transfer_profiles_kept(&mut graph, &g, 0.5)
        });
        let taken = kept.iter().filter(|&&k| k).count();
        // One height per vertex where a copied road meets one the copy did
        // not reach (I5).
        let joined = ocw_worldgen::surface_solve::join_vertices(&mut graph, &kept);
        // A copy of the context's solved heights (B3's output), not a
        // writer of its own (spec 4.8.10 Q2 (b)).
        quality_cmd::graph_stage(ocw_worldgen::surface_solve::STAGE_CONTEXT, &graph);
        println!(
            "context: {} road edges up to {CONTEXT_DEG}° around the box; {taken} of {} profiles taken from them, {joined} road ends joined to their vertex",
            g.edges.len(),
            graph.edges.len()
        );
        (g, cspans)
    });
    Profiled {
        graph,
        stats,
        spans,
        portals,
        context,
    }
}

fn route(args: RouteArgs) {
    let (region, context) = cut_region(&args.src.poly, args.bbox, args.origin, args.projection);
    let proj = region.projection();
    let near = context.clone().unwrap_or_else(|| region.clone());
    let osm = read_osm(&args.src.pbf, &near);
    let dem = load_dem(&args.src, &near);
    // The same cleaning as the package, so the route has its road heights.
    let inputs = (!args.no_clean).then(|| read_area_inputs(&args.src.pbf, &near, &proj, false));
    let water = inputs
        .as_ref()
        .map(|i| ocw_worldgen::bridges::WaterTest::new(&i.areas, &i.lines, &i.outlines));
    let graph = profiled_graph(&osm, &dem, &region, context, water.as_ref(), None).graph;
    let (a, b) = (
        proj.project(args.from.0, args.from.1),
        proj.project(args.to.0, args.to.1),
    );
    let (va, vb) = (
        graph.nearest_vertex(a).expect("graph"),
        graph.nearest_vertex(b).expect("graph"),
    );
    let Some(path) = graph.shortest_path(va, vb, ocw_worldgen::route::road_cost) else {
        eprintln!("no path between the two points");
        std::process::exit(1);
    };
    let points = ocw_worldgen::route::path_points(&graph, &path);
    let (mut min, mut max) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in &points {
        min = [min[0].min(p[0]), min[1].min(p[2])];
        max = [max[0].max(p[0]), max[1].max(p[2])];
    }
    let cell = 20.0;
    let origin = [min[0] - args.margin, min[1] - args.margin];
    let nx = ((max[0] - min[0] + 2.0 * args.margin) / cell).ceil() as usize + 1;
    let nz = ((max[1] - min[1] + 2.0 * args.margin) / cell).ceil() as usize + 1;
    let mut heights = Vec::with_capacity(nx * nz);
    for k in 0..nz {
        for i in 0..nx {
            let (lat, lon) =
                proj.unproject([origin[0] + i as f64 * cell, origin[1] + k as f64 * cell]);
            heights.push(dem.elevation(lat, lon).unwrap_or(0.0) as f32);
        }
    }
    let length: f64 = path.iter().map(|&(e, _)| graph.edges[e].length_m()).sum();
    let gain: f64 = points
        .windows(2)
        .map(|w| (w[1][1] - w[0][1]).max(0.0))
        .sum();
    let names: Vec<String> = {
        let mut v: Vec<String> = Vec::new();
        for &(e, _) in &path {
            if let Some(n) = &graph.edges[e].name
                && v.last() != Some(n)
            {
                v.push(n.clone());
            }
        }
        v
    };
    let file = ocw_world::RouteFile {
        name: args.name.clone(),
        origin: proj.origin(),
        projection: match proj {
            ocw_world::geo::Projection::Utm(u) => Some(u),
            ocw_world::geo::Projection::Local(_) => None,
        },
        width_m: 6.5,
        points,
        surfaces: ocw_worldgen::route::path_surfaces(&graph, &path),
        grid: Some(ocw_world::ElevationGrid {
            origin,
            cell,
            nx,
            nz,
            heights,
        }),
    };
    if let Some(dir) = args.out.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&args.out, file.to_text()).expect("write route");
    println!(
        "{}: {:.1} km, {:.0} m climbing, {} edges, {} points, terrain {nx}x{nz} at {cell} m",
        args.name,
        length / 1000.0,
        gain,
        path.len(),
        file.points.len()
    );
    println!("via: {}", names.join(" > "));
    // Steepest stretches of the final route (25 m windows).
    let mut walked = 0.0;
    let mut steep: Vec<(f64, f64, usize)> = Vec::new();
    let mut edge_at = Vec::new();
    for &(e, _) in &path {
        let n = (graph.edges[e].length_m() / 5.0).ceil() as usize;
        edge_at.extend(std::iter::repeat_n(e, n.max(1)));
    }
    for i in 0..file.points.len().saturating_sub(5) {
        let (a, b) = (file.points[i], file.points[i + 5]);
        // Along the road, not the chord (which cuts hairpins short).
        let run = file.points[i..=i + 5]
            .windows(2)
            .map(|w| ((w[1][0] - w[0][0]).powi(2) + (w[1][2] - w[0][2]).powi(2)).sqrt())
            .sum::<f64>()
            .max(1e-6);
        steep.push((
            (b[1] - a[1]) / run,
            walked,
            edge_at.get(i).copied().unwrap_or(0),
        ));
        walked += ((file.points[i + 1][0] - a[0]).powi(2) + (file.points[i + 1][2] - a[2]).powi(2))
            .sqrt();
    }
    steep.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
    for (g, at, e) in steep.iter().take(3) {
        let e = &graph.edges[*e];
        println!(
            "  steepest: {:+.1} % at {:.2} km ({:?} {} m, {}, way {})",
            g * 100.0,
            at / 1000.0,
            e.class,
            e.length_m().round(),
            e.name.as_deref().unwrap_or("unnamed"),
            e.osm_way
        );
    }
    println!("route file: {}", args.out.display());
}

/// How far beyond a `--bbox` part the roads shape its profiles and terrain
/// (degrees, about 1 km).
const CONTEXT_DEG: f64 = 0.01;

struct RouteArgs {
    src: SourceArgs,
    from: (f64, f64),
    to: (f64, f64),
    name: String,
    margin: f64,
    out: PathBuf,
    bbox: Option<Region>,
    origin: Option<(f64, f64)>,
    projection: ocw_worldgen::build::ProjectionChoice,
    no_clean: bool,
}

fn parse_bbox(s: &str) -> Result<Region, String> {
    let v: Vec<f64> = s
        .split(',')
        .map(|p| p.trim().parse::<f64>().map_err(|e| format!("{p}: {e}")))
        .collect::<Result<_, _>>()?;
    match v[..] {
        [min_lat, min_lon, max_lat, max_lon] if min_lat < max_lat && min_lon < max_lon => {
            Ok(Region::bbox(min_lat, min_lon, max_lat, max_lon))
        }
        _ => Err("expected south,west,north,east with south < north and west < east".into()),
    }
}

struct PackageArgs {
    src: SourceArgs,
    name: String,
    samples: u32,
    margin_tiles: i32,
    tiles_near_roads: bool,
    land_tiles: bool,
    landuse_cells: u32,
    no_areas: bool,
    water_detail: bool,
    no_clean: bool,
    bbox: Option<Region>,
    origin: Option<(f64, f64)>,
    projection: ocw_worldgen::build::ProjectionChoice,
    time_zone: Option<String>,
    out: PathBuf,
    /// The world patch stack (spec §14 Phase 16 16C), in order.
    patches: Vec<ocw_world::patch::LoadedPatch>,
    /// Fail on an operation whose target is gone (16H Q7 (a)).
    strict_patch: bool,
    /// The DTM heights kept in memory, and where the rest waits.
    dem_cache_mb: u64,
    dem_spill_dir: Option<PathBuf>,
    /// A piece on the region's solved roads (spec 4.7.3 Q7 (C)).
    roads: Option<PathBuf>,
    piece_margin_tiles: i32,
}

/// The time zone a package gets (spec §14 Phase 9): `--time-zone` (checked
/// against the tzdb), else the zone of the region at the origin.
fn package_time_zone(given: Option<String>, origin: (f64, f64)) -> Result<String, String> {
    let zone = given.unwrap_or_else(|| ocw_sky::zone::zone_for(origin.0, origin.1));
    ocw_sky::Zone::get(&zone).map(|z| z.id().to_owned())
}

/// Prints the heights of the ways of `OCW_TRACE_WAYS` (OSM ids, commas)
/// after a road-height stage: which one moved a way off its terrain.
fn trace_ways(what: &str, g: &ocw_world::graph::RoadGraph) {
    let Ok(ways) = std::env::var("OCW_TRACE_WAYS") else {
        return;
    };
    let ways: Vec<i64> = ways
        .split(',')
        .filter_map(|w| w.trim().parse().ok())
        .collect();
    for (i, e) in g.edges.iter().enumerate() {
        if ways.contains(&e.osm_way) {
            let n = e.profile.len();
            let step = (n / 24).max(1);
            let h: Vec<String> = (0..n)
                .filter(|k| k % step == 0 || k + 1 == n)
                .map(|k| format!("{:.1}", e.profile[k]))
                .collect();
            println!(
                "trace {what}: w{} edge {i} v{} -> v{} {:.0} m: {}",
                e.osm_way,
                e.from.0,
                e.to.0,
                e.length_m(),
                h.join(" ")
            );
        }
    }
}

/// Stops the build when a way that is no bridge, tunnel or detected deck
/// lies far from its terrain (spec 4.3 *Roads stay at their terrain*,
/// [`ocw_worldgen::terrain_check`]).
fn check_terrain(
    g: &ocw_world::graph::RoadGraph,
    spans: &[ocw_worldgen::bridges::Span],
    proj: &ocw_world::geo::Projection,
    ground: &(impl Fn([f64; 2]) -> Option<f64> + Sync),
) {
    use ocw_worldgen::terrain_check as tc;
    let decks: Vec<(usize, f64, f64)> = spans.iter().map(|s| (s.edge, s.from_m, s.to_m)).collect();
    let far = tc::check(g, &decks, ground);
    if far.is_empty() {
        println!(
            "terrain check: no way outside a bridge or tunnel over {} m from its terrain",
            tc::FAR_M
        );
        return;
    }
    eprintln!(
        "terrain check: {} way(s) outside a bridge or tunnel over {} m from their terrain (the ground within {} m):",
        far.len(),
        tc::FAR_M,
        tc::AROUND_M
    );
    for f in far.iter().take(40) {
        let e = &g.edges[f.edge];
        let (lat, lon) =
            proj.unproject(ocw_worldgen::surface_solve::point_along(&e.points, f.at_m));
        eprintln!(
            "  {:+.1} m: w{} {:?}{} edge {} at {:.0} of {:.0} m, height {:.1}, ground {:.1} – {:.1}, {lat:.5},{lon:.5}",
            f.off_m(),
            e.osm_way,
            e.class,
            e.name.as_deref().map_or(String::new(), |n| format!(" {n}")),
            f.edge,
            f.at_m,
            e.length_m(),
            f.height_m,
            f.ground_m[0],
            f.ground_m[1]
        );
    }
    if tc::stops() {
        eprintln!("the build stops here (OCW_TERRAIN_CHECK=list only lists them)");
        std::process::exit(1);
    }
}

/// The stored road profiles' check (spec 4.3 *Grade limits*): too steep,
/// kinks, humps, with the worst places.
fn print_profile_check(g: &ocw_world::graph::RoadGraph, proj: &ocw_world::geo::Projection) {
    let c = ocw_worldgen::profile_check::check(g);
    println!("{}", c.summary());
    for (what, v, unit, scale) in [
        ("too steep", &c.too_steep, "%", 100.0),
        ("kink", &c.kinks, "points", 100.0),
        ("hump", &c.humps, "cm", 100.0),
    ] {
        for f in v.iter().take(5) {
            let e = &g.edges[f.edge];
            let (lat, lon) =
                proj.unproject(ocw_worldgen::surface_solve::point_along(&e.points, f.at_m));
            println!(
                "  {what} {:+.1} {unit}: w{} {:?}{} edge {} at {:.0} of {:.0} m, {lat:.5},{lon:.5}",
                f.value * scale,
                e.osm_way,
                e.class,
                e.name.as_deref().map_or(String::new(), |n| format!(" {n}")),
                f.edge,
                f.at_m,
                e.length_m()
            );
        }
    }
}

/// The build log of the joint height solve (spec 4.8.10 B3, W3): the
/// summary, each block, and the stretches whose source is steeper than
/// their class allows (listed with their place, never silently).
fn print_solve(
    st: &ocw_worldgen::surface_solve::Stats,
    g: &ocw_world::graph::RoadGraph,
    proj: &ocw_world::geo::Projection,
) {
    println!("{}", st.summary());
    print_profile_check(g, proj);
    for b in &st.blocks {
        println!(
            "  block {:?}: {} own + {} context roads, {} unknowns, {} rows, L {} non-zeros, {} iterations ({} factorisations){}, residual {:.1e} m, {:.2} s (rows {:.2} s, QP {:.2} s)",
            b.block,
            b.own_edges,
            b.context_edges,
            b.unknowns,
            b.rows,
            b.nnz_l,
            b.iterations,
            b.factorisations,
            if b.solved { "" } else { " – iteration limit" },
            b.prim_res,
            b.seconds,
            b.prepare_s,
            b.qp_s
        );
    }
    for r in &st.relaxed {
        let (lat, lon) = proj.unproject(r.at);
        println!("  relaxed {} by {:.3} at {lat:.5},{lon:.5}", r.kind, r.over);
    }
    for w in &st.worst_moves {
        let e = &g.edges[w.edge];
        let (lat, lon) =
            proj.unproject(ocw_worldgen::surface_solve::point_along(&e.points, w.at_m));
        println!(
            "  moved {:+.2} m from its own profile: w{} {:?}{}{} edge {} at {:.0} of {:.0} m, {lat:.5},{lon:.5}",
            w.moved_m,
            e.osm_way,
            e.class,
            if w.capped { " (capped)" } else { "" },
            if e.bridge {
                " bridge"
            } else if e.tunnel {
                " tunnel"
            } else {
                ""
            },
            w.edge,
            w.at_m,
            e.length_m()
        );
    }
    let mut steep = st.source_steep.clone();
    steep.sort_by(|a, b| b.grade.abs().total_cmp(&a.grade.abs()));
    for s in steep.iter().take(10) {
        let e = &g.edges[s.edge];
        let (lat, lon) =
            proj.unproject(ocw_worldgen::surface_solve::point_along(&e.points, s.at_m));
        println!(
            "  source steeper than its class: w{} {:?} {:.1} % (limit {:.0} %) at {lat:.5},{lon:.5}",
            e.osm_way,
            e.class,
            s.grade * 100.0,
            s.limit * 100.0
        );
    }
}

/// The build log line of the junction passes (spec §4.8.8 J2).
fn print_reconcile(kinks: usize, rs: &ocw_worldgen::junctions::ReconcileStats) {
    println!(
        "junctions: {kinks} profile samples rounded across through junctions; {} junction surfaces, {} profile samples set to the drawn surface (up to {:.2} m; {} of them on longer side-road blends), {} rounds (last {:.4} m), afterwards {} of {} samples more than 1 cm off the drawn surface (at most {:.3} m)",
        rs.patches,
        rs.samples,
        rs.max_change_m,
        rs.longer_blend_samples,
        rs.rounds,
        rs.last_round_m,
        rs.residual_over_1cm,
        rs.residual_samples,
        rs.residual_m,
    );
    println!(
        "junctions: {} blended junctions laid on their plane, {} samples set on it and on the curves from it (Q7 (c))",
        rs.planes, rs.plane_samples
    );
    println!(
        "junctions: the largest difference at edge {} sample {}",
        rs.residual_at.0, rs.residual_at.1
    );
    println!(
        "junctions: grade limits again after the blend ({} cycles): {} road profiles, {} samples moved (up to {:.2} m); intervals steeper than their class limit + 1 %: {} after the blend -> {} near a junction, {} where the source is steeper (source_steep), {} with too little room between junction surfaces (junction_room), {} elsewhere",
        rs.relimit_cycles,
        rs.relimit.edges,
        rs.relimit.samples,
        rs.relimit.max_change_m,
        rs.steep_before,
        rs.steep_intervals,
        rs.steep_source,
        rs.steep_room,
        rs.steep_other
    );
}

/// What the junction sections hold, for the build log.
fn junction_summary(j: &ocw_world::junction::section::JunctionData) -> String {
    let (patches, rules, settled) = j
        .index
        .as_ref()
        .map_or((0, 0, false), |i| (i.patches(), i.rules.len(), i.settled()));
    let (strips, unmatched) = j.strip_edges.as_ref().map_or((0, 0), |s| {
        let all: Vec<u32> = s.tiles.values().flatten().copied().collect();
        (
            all.len(),
            all.iter()
                .filter(|&&e| e == ocw_world::junction::section::NO_EDGE)
                .count(),
        )
    });
    format!(
        "junctions (JNCT, RDGE): {patches} junction surfaces, {} mitres{}; {strips} strips with their edge ({unmatched} unmatched)",
        rules - patches,
        if settled {
            ", profiles reconciled and terrain settled"
        } else {
            ""
        }
    )
}

/// The junction sections and the terrain settled under the junction
/// surfaces of `pkg`'s graph (spec §4.8.8 J2). Returns the settle stats.
fn settle_junctions(pkg: &mut ocw_world::WorldPackage) -> ocw_worldgen::clean::SettleStats {
    let samples = match pkg.graph.as_ref() {
        Some(g) => {
            let js = ocw_worldgen::junctions::junction_set(g);
            ocw_worldgen::junctions::surface_samples(g, &js, 0.5)
        }
        None => Vec::new(),
    };
    ocw_worldgen::clean::settle_terrain_under_surfaces(pkg, 0.05, &samples)
}

/// How often [`settle_under_drawn_roads`] lays the ground at most.
const SETTLE_ROUNDS: usize = 6;

/// Lays the ground and the water of `pkg` under its roads **as drawn**
/// (spec 4.8.6 *Rule: nothing obstructs the road*, stage 3): the terrain
/// grid under every carriageway point of the strips with their rounded
/// corners, the junction surfaces and the places
/// ([`settle_junctions`] knows the strips and junction surfaces of the
/// graph only), the lakes' levels under the roads beside them, the streams
/// cut where they cross one. After the junctions are stored; again after
/// any step that raises the ground. Returns the report's lines.
fn settle_under_drawn_roads(pkg: &mut ocw_world::WorldPackage) -> Vec<String> {
    settle_changed(pkg, &mut ground_marks::Marks::default())
}

/// [`settle_under_drawn_roads`] where something changed since `had` was
/// taken (nowhere yet: everywhere); `had` is then what it left.
fn settle_changed(pkg: &mut ocw_world::WorldPackage, had: &mut ground_marks::Marks) -> Vec<String> {
    // Again where the water got a bank: the ground raised there is kept off
    // the roads as any other.
    const BANK_ROUNDS: usize = 6;
    let mut out = Vec::new();
    let mut shores = ocw_worldgen::water_under_roads::Shores::default();
    for look in 0..BANK_ROUNDS {
        // What lies on a tube's floor is laid once: again and again it ate
        // into the hill behind the portal (Tenerife, way 25344485: 10 m).
        let (lines, banks) = settle_once(pkg, had, &mut shores, look == 0);
        out.extend(lines);
        if !banks {
            // (The last look may have dried up some water, which puts
            // nothing on a road.)
            *had = ground_marks::Marks::of(pkg);
            break;
        }
    }
    // Where the water is gone for good the ground is filled up again, and
    // kept off the roads as any other.
    let f = ocw_worldgen::water_under_roads::fill_dried(pkg, &mut shores, &roads_beside);
    if f.raised > 0 {
        out.push(format!(
            "clean: beds of water that dried up filled back to the land round them: {} vertices raised (up to {:.1} m, {:.0} m³)",
            f.raised, f.max_raised_m, f.volume_m3
        ));
        out.extend(settle_once(pkg, had, &mut shores, false).0);
        *had = ground_marks::Marks::of(pkg);
    }
    out
}

/// One look of [`settle_changed`]: its lines, and whether it raised a bank.
/// With `roofed` the ground on the floors of tubes is laid too.
fn settle_once(
    pkg: &mut ocw_world::WorldPackage,
    had: &mut ground_marks::Marks,
    shores: &mut ocw_worldgen::water_under_roads::Shores,
    roofed: bool,
) -> (Vec<String>, bool) {
    use ocw_render::road_rules::drawn;
    use ocw_worldgen::water_under_roads as wr;
    let t = Instant::now();
    // Again until nothing is left: how far the ground in front of a portal is
    // cut away when drawn hangs on the ground there, and laid under a road
    // beside it the cut can end sooner (Andorra, 2026-12-26: 44 m² of ground
    // came out on the road of way 124674263).
    let mut s = ocw_worldgen::clean::SettleStats::default();
    let mut tiles = had.changed(pkg);
    let mut looked = tiles.clone();
    for round in 0..SETTLE_ROUNDS {
        *had = ground_marks::Marks::of(pkg);
        let ground = drawn::buried(pkg, Some(&tiles), 0.05, roofed && round == 0);
        let r = ocw_worldgen::clean::settle_terrain_in(pkg, 0.05, &ground, Some(&tiles));
        // The next round looks only where this one laid the ground.
        tiles = had.changed(pkg);
        looked.extend(&tiles);
        s.violations += r.violations;
        s.vertices_lowered += r.vertices_lowered;
        s.max_lowered_m = s.max_lowered_m.max(r.max_lowered_m);
        if r.max_lowered_m < 0.01 {
            break;
        }
    }
    let mut out = vec![format!(
        "clean: terrain settled under the roads as drawn in {} of {} tiles: {} samples poked through, {} vertices lowered (up to {:.2} m)",
        looked.len(),
        pkg.tiles.len(),
        s.violations,
        s.vertices_lowered,
        s.max_lowered_m
    )];
    let shared: &ocw_world::WorldPackage = pkg;
    let streams = wr::StreamCells::new(shared);
    // A lake over a tunnel stays; a stream running into its mouth does not
    // (one over its roof lies higher than any road's profile).
    let wet = drawn::in_and_out(shared, Some(&looked), &|p, roof| {
        streams.holds(p) || (roof.is_none() && wr::grid_water_over(shared, p))
    });
    let open: Vec<[f64; 3]> = (wet.iter().filter(|w| w.1.is_none()))
        .map(|w| w.0)
        .collect();
    let wet: Vec<[f64; 3]> = wet.into_iter().map(|w| w.0).collect();
    let w = wr::lower_water_under_roads(pkg, &open, shores, &roads_beside);
    *had = ground_marks::Marks::of(pkg);
    // Every grid point left out, for looking at them (`x,z,level,over`).
    if let Some(path) = std::env::var_os("OCW_WATER_LEFT_OUT") {
        let l: String = (w.left_out.iter())
            .map(|o| {
                format!(
                    "{:.0},{:.0},{:.2},{:.2}\n",
                    o.at[0], o.at[1], o.level_m, o.over_m
                )
            })
            .collect();
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::write(&path, old + &l);
    }
    let bank = (!w.left_out.is_empty()).then(|| {
        let near = roads_beside(pkg, &w.left_out);
        wr::bank_beside_roads(pkg, &w.left_out, &near)
    });
    let c = wr::cut_streams_at_roads(pkg, &wet);
    out.push(format!(
        "clean: water kept off the roads as drawn: {} samples covered by lakes and rivers, {} levels lowered (up to {:.2} m), {} left out; {} stretches of streams cut under roads ({:.0} m), {:.0} m narrowed beside one; {:.1} s",
        w.violations,
        w.lowered,
        w.max_lowered_m,
        w.left_out.len(),
        c.cuts,
        c.cut_m,
        c.narrowed_m,
        t.elapsed().as_secs_f64()
    ));
    if !w.left_out.is_empty() {
        let worst: Vec<String> = (w.left_out.iter().take(10))
            .map(|l| format!("{:.0},{:.0} ({:.1} m)", l.at[0], l.at[1], l.over_m))
            .collect();
        out.push(format!(
            "clean: water levels too high for the road beside them (the water ends before it), the worst at x,z: {}",
            worst.join("; ")
        ));
    }
    if let Some(b) = &bank {
        out.push(format!(
            "clean: a bank between that water and the road: {} vertices raised (up to {:.1} m), {} more left dry, {} cells without water coloured as the ground beside",
            b.raised, b.max_raised_m, b.dry, b.recoloured
        ));
    }
    let s = wr::close_shores(pkg, shores, &roads_beside);
    if let Some(path) = std::env::var_os("OCW_WATER_LEFT_OUT") {
        let l: String = (s.dry.iter())
            .map(|d| format!("{:.0},{:.0},{:.2},{:.1},dry\n", d[0], d[1], d[2], d[3]))
            .collect();
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::write(&path, old + &l);
    }
    out.push(format!(
        "clean: shores: the water ended in the air at {} grid points, now at {}; {} small waters brought down as a whole, {} vertices of filled beds dug out, {} raised to a shore (up to {:.1} m), {} left dry, {} cells without water coloured as the ground beside",
        s.floating, s.left, w.ponds + s.ponds, s.deepened, s.raised, s.max_raised_m, s.dry.len(), s.recoloured
    ));
    (out, s.raised > 0 || bank.is_some_and(|b| b.raised > 0))
}

/// The drawn roads round the water taken away (`left_out`), a point every
/// metre: what its bank is measured from.
fn roads_beside(
    pkg: &ocw_world::WorldPackage,
    left_out: &[ocw_worldgen::water_under_roads::LeftOut],
) -> Vec<[f64; 3]> {
    use ocw_world::package::TileKey;
    let reach = ocw_worldgen::water_under_roads::bank_reach_m(pkg);
    let size = f64::from(pkg.tile_size_m);
    let cell = |x: f64, z: f64| ((x / reach).floor() as i64, (z / reach).floor() as i64);
    let mut near = std::collections::HashSet::new();
    let mut tiles = std::collections::BTreeSet::new();
    for l in left_out {
        let c = cell(l.at[0], l.at[1]);
        near.extend((-1..=1).flat_map(|i| (-1..=1).map(move |k| (c.0 + i, c.1 + k))));
        for (a, b) in [
            (-reach, -reach),
            (reach, -reach),
            (-reach, reach),
            (reach, reach),
        ] {
            tiles.insert(TileKey::containing([l.at[0] + a, l.at[1] + b], size));
        }
    }
    let want = |p: [f64; 3]| near.contains(&cell(p[0], p[2]));
    ocw_render::road_rules::drawn::thinned(pkg, Some(&tiles), 1.0, &want)
}

/// How often the ground is shaped round the tunnels and settled under the
/// roads at most.
const TUNNEL_ROUNDS: usize = 6;

/// The roads as drawn within a mound's reach of the tunnels.
fn drawn_near_tunnels(pkg: &ocw_world::WorldPackage) -> Vec<[f64; 3]> {
    const CELL_M: f64 = 25.0;
    let cell = |x: f64, z: f64| ((x / CELL_M).floor() as i64, (z / CELL_M).floor() as i64);
    let mut near = std::collections::HashSet::new();
    for e in pkg.graph.iter().flat_map(|g| &g.edges).filter(|e| e.tunnel) {
        let n = (e.length_m() / 10.0).ceil() as usize;
        for k in 0..=n {
            let s = e.length_m() * k as f64 / n.max(1) as f64;
            let p = ocw_world::tunnels::point_dir(&e.points, s).0;
            let c = cell(p[0], p[1]);
            near.extend((-1..=1).flat_map(|i| (-1..=1).map(move |k| (c.0 + i, c.1 + k))));
        }
    }
    if near.is_empty() {
        return Vec::new();
    }
    let size = f64::from(pkg.tile_size_m);
    let tiles = (near.iter())
        .flat_map(|&(i, k)| {
            // (A tile's strips reach a little over its border.)
            [(-0.5, -0.5), (1.5, -0.5), (-0.5, 1.5), (1.5, 1.5)].map(|(a, b)| {
                let at = [(i as f64 + a) * CELL_M, (k as f64 + b) * CELL_M];
                ocw_world::package::TileKey::containing(at, size)
            })
        })
        .collect();
    let want = |p: [f64; 3]| near.contains(&cell(p[0], p[2]));
    ocw_render::road_rules::drawn::touched(pkg, Some(&tiles), &want)
}

/// What a piece takes from its region's roads file besides the graph
/// (spec 4.7.3 Q7 (C)).
struct FromRoads {
    index: Option<std::sync::Arc<ocw_world::junction::section::JunctionIndex>>,
    road_layers: Option<ocw_world::road_layers::RoadLayers>,
    /// The region's bus stops and lines, car parks and aerodromes.
    package_wide: Option<roads_cmd::PackageWide>,
    region: Option<ocw_world::region::PackageRegion>,
    time_zone: Option<String>,
    water: Option<ocw_worldgen::water::SolvedWater>,
}

/// The junction rules and outlines of `graph` with the places and their
/// solved surfaces (section JNCT, layout 6), from the graph and each
/// edge's OSM dress alone – the same in a package and in the roads pass
/// of a region (spec 4.7.3 Q7 (C)).
fn junctions_of(
    graph: &ocw_world::graph::RoadGraph,
    portals: &ocw_worldgen::junction_heights::SharedPortals,
    clean: bool,
    dress: &[Option<ocw_world::RoadDress>],
    report: &mut Vec<String>,
) -> std::sync::Arc<ocw_world::junction::section::JunctionIndex> {
    let index = std::sync::Arc::new(stage("junction sections (JNCT)", || {
        ocw_worldgen::junctions::junction_index(graph, clean)
    }));
    let (places, lines) = stage("places (JNCT layout 6)", || {
        let side = ocw_worldgen::road_places::side_dress(graph, dress);
        ocw_worldgen::road_places::places_with_portals(
            graph,
            index.clone(),
            &side,
            Some(ocw_world::junction::PASS_BLOCK_M),
            portals,
        )
    });
    report.extend(lines);
    if places.is_empty() {
        return index;
    }
    let mut i = (*index).clone();
    i.places = places.into();
    std::sync::Arc::new(i)
}

/// Cuts the bridges' railings back (and leaves out abutments, piers and
/// arches) at the package's junction surfaces and places once they are
/// stored (`ocw_world::bridge_clip`; the bridges are made before them, so
/// their first clip saw only the carriageways): the report line, `None`
/// without bridges.
fn clip_bridges_again(pkg: &mut ocw_world::WorldPackage) -> Option<String> {
    pkg.bridges.as_ref()?;
    let st = stage("bridges at junction surfaces and places (BRRL)", || {
        ocw_world::bridge_clip::clip_bridges(pkg)
    });
    Some(format!(
        "bridges at the junction surfaces and places (BRRL): {}",
        st.summary()
    ))
}

/// The folder of the DTM's scratch files: `dir`, default the folder of
/// `out`.
fn park_dir(dir: Option<PathBuf>, out: &std::path::Path) -> PathBuf {
    dir.unwrap_or_else(|| match out.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
        _ => PathBuf::from("."),
    })
}

/// Parks a DTM larger than `cache_mb` in a scratch file in `dir` (default:
/// the folder of `out`), its recently used tiles in memory (spec 4.7
/// *Build memory*; every height stays the same).
fn park_dem(dem: &mut Dem, cache_mb: u64, dir: Option<PathBuf>, out: &std::path::Path) {
    let dir = park_dir(dir, out);
    let cache = usize::try_from(cache_mb.saturating_mul(1 << 20)).unwrap_or(usize::MAX);
    let _ = std::fs::create_dir_all(&dir);
    match stage("park the DTM", || dem.spill_grids(&dir, cache)) {
        Ok(true) => println!(
            "dem: {:.0} MB of grid heights parked in {}, {cache_mb} MB of tiles kept in memory",
            dem.grid_bytes() as f64 / 1e6,
            dir.display()
        ),
        Ok(false) => {}
        Err(e) => {
            eprintln!("{}: {e} (the DTM cannot be parked on disk)", dir.display());
            std::process::exit(1);
        }
    }
}

/// The terrain's depth under the roads of a trial build
/// (`OCW_ROAD_CLEARANCE_M`, metres, 0 – 2; spec 4.3 *Resolution
/// decision*), `None` for the default [`ocw_worldgen::package::ROAD_CLEARANCE_M`].
fn road_clearance_env() -> Option<f64> {
    let v = std::env::var("OCW_ROAD_CLEARANCE_M").ok()?;
    match v.trim().parse::<f64>() {
        Ok(m) if (0.0..=2.0).contains(&m) => Some(m),
        _ => {
            eprintln!("OCW_ROAD_CLEARANCE_M={v}: not a depth of 0 – 2 m");
            std::process::exit(2);
        }
    }
}

/// `world-builder roads` (spec 4.7.3 Q7 (C), pass 1): the solved roads of
/// the whole region, written to `out` for its pieces.
#[allow(clippy::too_many_arguments)]
fn solved_roads(
    src: SourceArgs,
    name: &str,
    bbox: Option<Region>,
    origin: Option<(f64, f64)>,
    projection: ocw_worldgen::build::ProjectionChoice,
    time_zone: Option<String>,
    clean: bool,
    samples: u32,
    (margin_tiles, cover): (i32, ocw_worldgen::package::TileCover),
    out: &std::path::Path,
    dem_cache_mb: u64,
    dem_spill_dir: Option<PathBuf>,
) {
    let t = Instant::now();
    quality_cmd::begin_build();
    // With --bbox the region is the poly cut to the box; its context is
    // not built: the box is the whole region.
    let (region, _) = cut_region(&src.poly, bbox, origin, projection);
    let proj = region.projection();
    let osm = stage("read OSM roads", || {
        let osm = read_osm(&src.pbf, &region);
        stage_note("ways", osm.ways.len());
        stage_note("nodes", osm.nodes.len());
        osm
    });
    // Parked while read: the whole box's heights never sit in memory.
    let parked = park_dir(dem_spill_dir.clone(), out);
    let mut dem = stage("elevation (DEM)", || {
        load_dem_parked(&src, &region, Some(&parked))
    });
    park_dem(&mut dem, dem_cache_mb, dem_spill_dir, out);
    // The water test of the bridge detection; the areas go after it (the
    // raw OSM areas at once, spec 4.7 *Build memory*).
    let inputs = clean.then(|| {
        let mut i = stage("read OSM areas", || {
            read_area_inputs(&src.pbf, &region, &proj, false)
        });
        i.data = Default::default();
        i
    });
    let water_test = inputs.as_ref().map(|i| {
        stage("water test index", || {
            ocw_worldgen::bridges::WaterTest::new(&i.areas, &i.lines, &i.outlines)
        })
    });
    let profiled = stage("road graph", || {
        profiled_graph(&osm, &dem, &region, None, water_test.as_ref(), None)
    });
    // The whole package's tiles (not built): the bus stops, car parks and
    // aerodromes are those on them.
    let cover = stage("tile cover", || {
        ocw_worldgen::package::cover_keys(&profiled.graph, 1000.0, margin_tiles, cover, &|x, z| {
            let (lat, lon) = proj.unproject([x, z]);
            dem.elevation(lat, lon).unwrap_or(0.0)
        })
    });
    // The region's water levels: a river's level runs down its whole
    // chain, so the pieces take them from here.
    let water = inputs.as_ref().map(|i| {
        stage("water levels (region)", || {
            let spacing = 1000.0 / f64::from(samples.max(2) - 1);
            let ground = |p: [f64; 2]| {
                let (lat, lon) = proj.unproject(p);
                dem.elevation(lat, lon)
            };
            ocw_worldgen::water::WaterLevels::new(&i.water, spacing, &ground).solved(spacing)
        })
    });
    drop(water_test);
    drop(inputs);
    drop(dem);
    let Profiled {
        graph,
        stats,
        spans,
        portals,
        ..
    } = profiled;
    let dress = stage("road dress (edges)", || {
        let ways = ocw_worldgen::dress::way_dresses(&osm);
        let sidewalks = ocw_worldgen::dress::sidewalk_ways(&osm, &proj);
        ocw_worldgen::dress::edge_dresses(&graph, &ways, &sidewalks).0
    });
    let mut report = Vec::new();
    let index = junctions_of(&graph, &portals, clean, &dress, &mut report);
    let zone = package_time_zone(time_zone, region.origin()).unwrap_or_else(|e| {
        eprintln!("--time-zone: {e}");
        std::process::exit(2);
    });
    let road_layers = ocw_worldgen::plan_check::kept_road_layers(&graph);
    let (edges, fingerprint) = (graph.edges.len(), graph.fingerprint());
    let mut pkg = ocw_world::WorldPackage {
        name: name.to_string(),
        origin: proj.origin(),
        tile_size_m: 1000.0,
        samples,
        tiles: Default::default(),
        graph: Some(std::sync::Arc::new(graph)),
        landuse: None,
        buildings: None,
        bridges: None,
        routes: Vec::new(),
        region: Some(region.package_region()),
        time_zone: Some(zone.clone()),
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions: Some(std::sync::Arc::new(
            ocw_world::junction::section::JunctionData {
                index: Some(index),
                strip_edges: None,
                mini_roundabouts: None,
                wire: None,
            },
        )),
        traffic: None,
        aero: None,
        projection: None,
    };
    pkg.set_projection(proj);
    pkg.look.road_layers = road_layers;
    // The package-wide parts of the traffic (bus stops and lines, car
    // parks; TRFC) and the aerodromes (AERO) of the whole region: a piece
    // sees only its part of a bus line, so every piece copies them from
    // here unchanged (spec 4.7.3 Q7 (C)). The edges' rules and signals
    // stay the pieces' (each edge's from the piece that owns its middle).
    let traffic_summary = {
        let mut whole = pkg.clone();
        whole.tiles = cover
            .iter()
            .map(|&key| {
                (
                    key,
                    ocw_world::package::Tile {
                        key,
                        heights: Vec::new(),
                        roads: Vec::new(),
                    },
                )
            })
            .collect();
        let data = stage("traffic OSM read", || read_traffic_osm(&src.pbf, &whole));
        let st = stage("traffic (TRFC stops and lines, AERO)", || {
            ocw_worldgen::traffic::add_traffic(&mut whole, &osm, &data, &proj)
        });
        roads_cmd::keep_package_wide(&mut pkg, &whole);
        format!(
            "package-wide traffic on the region's {} tiles: {} bus stops, {} bus lines, {} car parks; aerodromes (AERO): {}",
            cover.len(),
            st.bus_stops,
            st.bus_routes,
            st.car_parks,
            st.aero_summary()
        )
    };
    let solved = roads_cmd::SolvedRoads {
        pkg,
        spans,
        plan_vertices: ocw_worldgen::junctions::kept_plan_vertices().map(|v| (*v).clone()),
        stats,
        water,
    };
    let size = stage("write", || roads_cmd::write(&solved, out)).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    for line in report {
        println!("{line}");
    }
    println!("{traffic_summary}");
    println!(
        "{name}: solved roads of the region, {edges} road edges ({:.0} km, graph {fingerprint:016x}), {} detected bridge spans, time zone {zone}, {:.1} MB, {:.1} s",
        solved.stats.length_km,
        solved.spans.len(),
        size as f64 / 1e6,
        t.elapsed().as_secs_f64()
    );
    println!("roads: {}", out.display());
}

fn package(args: PackageArgs) {
    let PackageArgs {
        src,
        name,
        samples,
        margin_tiles,
        tiles_near_roads,
        land_tiles,
        landuse_cells,
        no_areas,
        water_detail,
        no_clean,
        bbox,
        origin,
        projection,
        time_zone,
        out,
        patches,
        strict_patch,
        dem_cache_mb,
        dem_spill_dir,
        roads,
        piece_margin_tiles,
    } = args;
    if water_detail && samples != ocw_world::grid::GRID_SAMPLES {
        eprintln!("--water-detail requires the 5 m Earth grid");
        std::process::exit(2);
    }
    let t = Instant::now();
    quality_cmd::begin_build();
    // A piece on the region's solved roads (spec 4.7.3 Q7 (C), pass 2):
    // the graph and what was made from it come from the roads file.
    let solved = roads.as_ref().map(|f| {
        stage("read solved roads", || roads_cmd::read(f)).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    });
    let piece_box = bbox
        .as_ref()
        .map(|b| (b.min_lat, b.min_lon, b.max_lat, b.max_lon));
    let (region, context) = match (&solved, bbox) {
        // The piece's box itself is read (with load_box's margin), not
        // the region polygon cut to it: every tile whose middle lies in
        // the box is the piece's own.
        (Some(_), Some(b)) => (b, None),
        (Some(_), None) => (load_region(&src.poly), None),
        (None, bbox) => cut_region(&src.poly, bbox, origin, projection),
    };
    let proj = match &solved {
        Some(r) => {
            let p = r.pkg.projection();
            println!(
                "solved roads: {} road edges (graph {:016x}), projection {}",
                r.pkg.graph.as_ref().map_or(0, |g| g.edges.len()),
                r.pkg.graph.as_ref().map_or(0, |g| g.fingerprint()),
                p.describe()
            );
            p
        }
        None => region.projection(),
    };
    if water_detail && !matches!(proj, ocw_world::geo::Projection::Utm(_)) {
        eprintln!("--water-detail requires --projection utm or solved UTM roads");
        std::process::exit(2);
    }
    let near = context.clone().unwrap_or_else(|| region.clone());
    let mut osm = stage("read OSM roads", || read_osm(&src.pbf, &near));
    // World patches (spec §14 Phase 16 16C): the OSM tags first.
    let mut patching = Patching::new(&patches);
    if !patches.is_empty() {
        stage("patch: OSM ways", || patching.on_osm(&mut osm));
    }
    let parked = park_dir(dem_spill_dir.clone(), &out);
    let mut dem = stage("elevation (DEM)", || {
        load_dem_parked(&src, &near, Some(&parked))
    });
    park_dem(&mut dem, dem_cache_mb, dem_spill_dir, &out);
    let clean = !no_clean;
    let ta = Instant::now();
    let mut inputs = (!no_areas || clean).then(|| {
        stage("read OSM areas", || {
            read_area_inputs(&src.pbf, &near, &proj, water_detail)
        })
    });
    let read_s = ta.elapsed().as_secs_f64();
    // The building footprints now, so the raw OSM areas (most of the
    // memory read) can go before the road graph (spec 4.7 *Build memory*).
    let footprints = inputs.as_ref().filter(|_| !no_areas).map(|i| {
        stage("building footprints", || {
            (
                ocw_worldgen::buildings::footprints(&i.data, &proj),
                ocw_worldgen::buildings::part_footprints(&i.data, &proj),
            )
        })
    });
    if let Some(i) = inputs.as_mut() {
        i.data = Default::default();
    }
    let water_test = inputs.as_ref().filter(|_| clean).map(|i| {
        stage("water test index", || {
            ocw_worldgen::bridges::WaterTest::new(&i.areas, &i.lines, &i.outlines)
        })
    });
    // What the roads file brings besides the graph (the piece's): the
    // junction rules with their places, the roads' layers, the region and
    // the time zone of the whole region.
    let mut from_roads: Option<FromRoads> = None;
    let profiled = match solved {
        Some(r) => {
            let roads_cmd::SolvedRoads {
                pkg: rp,
                spans,
                plan_vertices,
                stats,
                water,
            } = r;
            // The junction surfaces the solve planned (the plan is made
            // before the solve: a piece cannot make it again).
            ocw_worldgen::junctions::keep_plan_vertex_flags(plan_vertices.map(std::sync::Arc::new));
            from_roads = Some(FromRoads {
                index: rp.junctions.as_ref().and_then(|j| j.index.clone()),
                package_wide: roads_cmd::PackageWide::of(&rp),
                road_layers: rp.look.road_layers,
                region: rp.region,
                time_zone: rp.time_zone,
                water,
            });
            let graph = rp
                .graph
                .map(|g| std::sync::Arc::try_unwrap(g).unwrap_or_else(|g| (*g).clone()))
                .unwrap_or_default();
            Profiled {
                graph,
                stats,
                spans,
                portals: Default::default(),
                context: None,
            }
        }
        None => stage("road graph", || {
            profiled_graph(
                &osm,
                &dem,
                &region,
                context,
                water_test.as_ref(),
                (!patches.is_empty()).then_some(&mut patching),
            )
        }),
    };
    let (graph, stats) = (&profiled.graph, &profiled.stats);
    let base = |x: f64, z: f64| {
        let (lat, lon) = proj.unproject([x, z]);
        dem.elevation(lat, lon).unwrap_or(0.0)
    };
    let (terrain_graph, terrain_spans) = profiled.terrain();
    // Cleaning: each road cuts through its nearest point only, with a small
    // margin; the terrain is settled under the strips afterwards (§4.8.3).
    let cut = if clean {
        0.5
    } else {
        ocw_worldgen::package::cut_margin_m(1000.0, samples)
    };
    stage_start("terrain conforming + tiles");
    let mut terrain = stage("terrain model", || {
        ocw_worldgen::package::GraphTerrain::new(terrain_graph, base, cut)
            .with_bridge_spans(terrain_spans.iter().copied())
    });
    if clean {
        terrain = terrain.nearest_point_only();
    }
    // A trial of the terrain's depth under the roads (spec 4.3 *Resolution
    // decision*): OCW_ROAD_CLEARANCE_M instead of ROAD_CLEARANCE_M.
    if let Some(m) = road_clearance_env() {
        println!("terrain under the roads: {m} m below the surface (OCW_ROAD_CLEARANCE_M)");
        terrain = terrain.with_clearance(m);
    }
    // A piece takes the tiles of the whole region's cover whose middle
    // lies in its box, and a ring of --piece-margin-tiles around them.
    let keep = |k: ocw_world::package::TileKey| match (&from_roads, piece_box) {
        (Some(_), Some(b)) => roads_cmd::piece_tile(&proj, b, piece_margin_tiles, k, 1000.0),
        _ => true,
    };
    let mut pkg = ocw_worldgen::package::build_package_on_tiles(
        &name,
        proj.origin(),
        graph,
        &terrain,
        1000.0,
        samples,
        margin_tiles,
        tile_cover(tiles_near_roads, land_tiles),
        &keep,
    );
    stage_end();
    pkg.set_projection(proj);
    pkg.region = match &from_roads {
        Some(r) => r.region.clone(),
        None => Some(region.package_region()),
    };
    if let (Some(_), Some(b)) = (&from_roads, piece_box) {
        let own = pkg
            .tiles
            .keys()
            .filter(|k| roads_cmd::own_tile(&proj, b, **k, 1000.0))
            .count();
        println!(
            "piece: {} tiles, {own} of them its own (middle in {:.4},{:.4},{:.4},{:.4}), {} in the {piece_margin_tiles} km margin",
            pkg.tiles.len(),
            b.0,
            b.1,
            b.2,
            b.3,
            pkg.tiles.len() - own
        );
    }
    // Road surfaces from OSM `surface` (section RSRF, Phase 8 T2), on the
    // strips as built (before any cleaning).
    let way_surfaces = ocw_worldgen::filter::way_surfaces(&osm);
    let surfaced = ocw_worldgen::package::apply_road_surfaces(&mut pkg, graph, |e| {
        patching
            .surface(e)
            .or_else(|| way_surfaces.get(&e.osm_way).copied())
            .unwrap_or_else(|| ocw_world::RoadSurface::of_class(e.class))
    });
    // Lit roads from OSM `lit` (section LITR, spec §14 Phase 9 S2): the
    // client places street lamps along them (and on untagged roads in
    // towns).
    let way_lit = ocw_worldgen::filter::way_lit(&osm);
    let lit = ocw_worldgen::package::apply_road_lit(&mut pkg, graph, |e| {
        way_lit.get(&e.osm_way).copied().unwrap_or_default()
    });
    // The road condition from OSM `smoothness`, `tracktype` and the
    // `surface` value (section RCND, spec §4.6 *Road damage*): the
    // renderer's cracks, potholes and loose stones.
    let way_conditions = ocw_worldgen::filter::way_conditions(&osm);
    let (conditioned, _) = ocw_worldgen::package::apply_road_condition(&mut pkg, graph, |e| {
        way_conditions.get(&e.osm_way).copied().unwrap_or_default()
    });
    let zone = match from_roads.as_ref().and_then(|r| r.time_zone.clone()) {
        Some(z) => z,
        None => package_time_zone(time_zone, region.origin()).unwrap_or_else(|e| {
            eprintln!("--time-zone: {e}");
            std::process::exit(2);
        }),
    };
    println!("time zone: {zone}");
    pkg.time_zone = Some(zone);
    let terrain_s = t.elapsed().as_secs_f64();
    let mut area_report = vec![format!(
        "road surfaces (RSRF): {surfaced} strips differ from their category's default"
    )];
    area_report.push(format!(
        "lit roads (LITR): {lit} strips with an OSM `lit` tag"
    ));
    area_report.push(format!(
        "road condition (RCND): {conditioned} strips with OSM smoothness / tracktype / surface"
    ));
    area_report.extend(smoothness_report(&pkg));
    // Lanes, markings, kerbs, sidewalks and crossings (section RDRS, Phase
    // 8 T5), on the strips as built.
    let dress = stage("road dress", || {
        let ways = ocw_worldgen::dress::way_dresses(&osm);
        let sidewalks = ocw_worldgen::dress::sidewalk_ways(&osm, &proj);
        let (edges, separate) = ocw_worldgen::dress::edge_dresses(graph, &ways, &sidewalks);
        let crossings = ocw_worldgen::dress::edge_crossings(&osm, graph, &proj);
        let s = ocw_worldgen::dress::apply_road_dress(&mut pkg, graph, &edges, &crossings);
        (s, separate, sidewalks.len(), edges)
    });
    area_report.push(format!(
        "road dress (RDRS): {} strips, {} marked, {} with sidewalks ({} edge sides from {} separate sidewalk ways), {} with cycle lanes; {} crossings / stop / give-way lines placed, {} not on a strip",
        dress.0.strips,
        dress.0.marked,
        dress.0.with_sidewalks,
        dress.1,
        dress.2,
        dress.0.cycle_lanes,
        dress.0.crossings,
        dress.0.crossings_missed
    ));
    let road_zone = stage("road zone index", || {
        ocw_worldgen::clean::RoadZone::new(terrain_graph, &terrain_spans)
    });
    let spacing = pkg.spacing_m();
    let ground = |p: [f64; 2]| {
        let (lat, lon) = proj.unproject(p);
        dem.elevation(lat, lon)
    };
    let mut detail = None;
    if let (false, Some(i)) = (no_areas, inputs.as_ref()) {
        let tl = Instant::now();
        let ls = stage("land use", || {
            ocw_worldgen::landuse::add_landuse_with_sea(
                &mut pkg,
                &i.areas,
                i.sea.area.as_ref(),
                &i.lines,
                landuse_cells,
            )
        });
        let landuse_s = tl.elapsed().as_secs_f64();
        area_report.push(format!(
            "areas: read {} areas, {} waterways, {} footprints in {read_s:.1} s",
            ls.areas,
            ls.water_lines,
            footprints.as_ref().map_or(0, |f| f.0.len())
        ));
        area_report.push(format!(
            "sea: {} ({} coastline rings in the area, {} open pieces)",
            if i.sea.area.is_some() {
                "yes, level 0 m"
            } else {
                "none"
            },
            i.sea.islands,
            i.sea.open
        ));
        area_report.push(format!(
            "land use (LUSE, {landuse_cells} cells/tile): {}; {} vertices under water, {} with a water level; {landuse_s:.1} s",
            landuse_summary(&ls.cells),
            ls.water_vertices,
            ls.level_vertices
        ));
        if clean {
            let lc = stage("clean land use", || {
                ocw_worldgen::clean::clean_landuse(pkg.landuse.as_mut().expect("land use"))
            });
            // Under a road the terrain keeps its road-conformed height.
            let road = |p: [f64; 2]| {
                road_zone
                    .covers(p, spacing)
                    .then(|| terrain.height(p[0], p[1]))
            };
            // A piece levels its water with the region's levels: a river's
            // level runs down its whole chain (spec 4.7.3 Q7 (C)).
            let solved = from_roads.as_ref().and_then(|r| r.water.as_ref());
            let levels = solved.and_then(|w| w.levels(&i.water, spacing, &ground));
            if solved.is_some() && levels.is_none() {
                eprintln!(
                    "warning: the roads file's water levels are for another --samples: the piece levels its own water"
                );
            }
            let levels = levels.unwrap_or_else(|| {
                ocw_worldgen::water::WaterLevels::new(&i.water, spacing, &ground)
            });
            let ws = stage("water levels", || {
                ocw_worldgen::water::level_water_with(&mut pkg, &levels, &road)
            });
            area_report.push(format!(
                "clean: land use {} slivers and {} gaps filled ({} cells); water {} river chains and {} lakes levelled ({} vertices, largest change {:.1} m), {} vertices under roads kept at road level",
                lc.slivers,
                lc.gaps,
                lc.cells,
                ws.river_chains,
                ws.lakes,
                ws.relevelled,
                ws.max_change_m,
                ws.restored_under_roads
            ));
            // The shorelines from the OSM outlines (spec 4.6, v6.58): the
            // terrain follows the signed distance to them, so the drawn
            // shore is the outline, not the grid's staircase.
            let outlines = ocw_worldgen::shore::outlines(&i.areas, i.sea.area.as_ref());
            let kept = footprints.as_ref().map_or_else(Default::default, |f| {
                let fp: Vec<Vec<[f64; 2]>> = f.0.iter().map(|b| b.outer.clone()).collect();
                ocw_worldgen::shore::kept_around_footprints(&fp, spacing)
            });
            let on_road = |p: [f64; 2]| road_zone.covers(p, spacing);
            let ss = stage("shorelines", || {
                ocw_worldgen::shore::fit_shores(&mut pkg, &outlines, &kept, &on_road)
            });
            area_report.push(shore_report(&ss));
            // The wide rivers at the region's levels (the same in a piece).
            let river_level = |p: [f64; 2]| levels.level_at(p);
            let rs = stage("rivers", || {
                ocw_worldgen::shore::rivers_with(
                    &mut pkg,
                    &i.lines,
                    &outlines,
                    &kept,
                    &on_road,
                    Some(&river_level),
                )
            });
            area_report.push(river_report(&rs));
            if let Some(network) = &i.network {
                let plan = stage("water detail survey", || {
                    // The final cell test also checks the actual settled
                    // road space and the kept building footprints.
                    ocw_worldgen::water::detail::Plan::survey(
                        network,
                        &levels,
                        &ground,
                        &|a, b, r| {
                            let mid = [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.];
                            [a, mid, b].iter().any(|&p| road_zone.covers(p, r + 0.4))
                        },
                    )
                });
                detail = Some((plan, kept));
            }
        }
    }
    // Nothing samples the DEM or the conformed terrain from here on.
    drop(terrain);
    let dem_reads = dem.spill_reads();
    drop(dem);
    if dem_reads > 0 {
        area_report.push(format!(
            "dem: {dem_reads} grid tiles read back from the scratch file"
        ));
    }
    if clean {
        // A light smoothing off the roads (spec §4.8.8 Q7 (d)), before the
        // building sites are levelled; the settling follows below.
        let (sm, sms) = stage("smooth terrain", || {
            ocw_worldgen::terrain_smooth::smooth_package_terrain(
                &mut pkg,
                ocw_worldgen::terrain_smooth::RADIUS_M,
                ocw_worldgen::terrain_smooth::MAX_CHANGE_M,
                false,
            )
        });
        area_report.push(smooth_report(&sm, &sms));
        if let (Some(fps), Some(wt)) = (footprints.as_ref(), water_test.as_ref()) {
            let outlines: Vec<Vec<[f64; 2]>> = fps.0.iter().map(|f| f.outer.clone()).collect();
            let keep = |p: [f64; 2]| road_zone.covers(p, spacing) || wt.is_water(p);
            let st = stage("building sites", || {
                ocw_worldgen::clean::level_building_sites(&mut pkg, &outlines, &keep)
            });
            area_report.push(format!(
                "clean: {} building sites levelled ({} vertices, up to {:.1} m)",
                st.sites, st.vertices, st.max_change_m
            ));
        }
        let ts = Instant::now();
        // Under the strips and the junction surfaces (spec §4.8.8 J2).
        let ss = stage("settle terrain under roads", || settle_junctions(&mut pkg));
        quality_cmd::package_stage(
            "settle terrain under roads",
            &pkg,
            ocw_worldgen::lint::Parts {
                borders: true,
                ..ocw_worldgen::lint::Parts::NONE
            },
        );
        area_report.push(format!(
            "clean: terrain settled under roads: {} samples poked through, {} vertices lowered (up to {:.2} m); {:.1} s",
            ss.violations,
            ss.vertices_lowered,
            ss.max_lowered_m,
            ts.elapsed().as_secs_f64()
        ));
    }
    if let Some((fps, parts)) = footprints.as_ref() {
        let tb = Instant::now();
        let bs = stage("buildings", || {
            ocw_worldgen::buildings::add_buildings(&mut pkg, fps, parts)
        });
        let buildings_s = tb.elapsed().as_secs_f64();
        area_report.push(format!(
            "buildings (BLDG): {} placed ({} gable roofs, {} with courtyards, BTAG: {} with OSM style facts, {} with a roof shape, {} pitched over a polygon), {} outside the tiles; parts (BPRT): {} of {} building:part footprints on {} buildings ({} covered by their parts); {buildings_s:.1} s",
            bs.placed,
            bs.gabled,
            bs.with_holes,
            bs.tagged,
            bs.shaped,
            bs.skeleton,
            bs.outside,
            bs.parts,
            bs.part_footprints,
            bs.with_parts,
            bs.covered
        ));
    }
    if clean {
        let ways: std::collections::HashMap<i64, &ocw_worldgen::osm::Tags> =
            osm.ways.iter().map(|w| (w.id, &w.tags)).collect();
        let tags = |id: i64| ways.get(&id).map(|t| (*t).clone());
        let spans = ocw_worldgen::bridges::all_spans(graph, &profiled.spans);
        let bs = stage("bridges", || {
            ocw_worldgen::bridges::make_bridges(&mut pkg, &spans, &tags)
        });
        area_report.push(format!(
            "bridges (BRDG): {} tagged, {} in outlines, {} over water and {} over gaps detected; {} beam, {} arch, {} truss, {} suspension, {} covered; {} piers, {} arches, {:.1} km; {}",
            bs.by_source[0],
            bs.by_source[1],
            bs.by_source[2],
            bs.by_source[3],
            bs.by_structure[0],
            bs.by_structure[1],
            bs.by_structure[2],
            bs.by_structure[3],
            bs.by_structure[4],
            bs.piers,
            bs.arches,
            bs.length_m / 1000.0,
            bs.clip.summary()
        ));
    }
    if !no_areas {
        // Static obstacles near the roads (section OBST, spec §14 Phase 12
        // K3): the OSM barriers and posts here; the tree cells and planted
        // trees come last, from the finished package (the plants stage
        // below, spec 4.6.1, decision 2026-12-11).
        let data = read_barriers(&src.pbf, &pkg);
        let st = stage("obstacles (OBST)", || {
            ocw_worldgen::obstacles::add_osm_obstacles(&mut pkg, &data, &proj)
        });
        area_report.push(format!("obstacles (OBST): {}", st.summary()));
    }
    {
        // Every road is rideable (spec 2.2.1, decision 2026-12-17): the
        // ones closed for bikes – by OSM or by a patch's `bike = "closed"`
        // (16H Q6) – get a "no bicycles" sign at each end of their
        // stretches, `bicycle=dismount` ones a "dismount" sign. On the
        // package's final graph (the signs' edge indices).
        let final_graph = pkg.graph.clone().unwrap_or_default();
        let sign_ways = ocw_worldgen::filter::BikeSignWays::of(&osm);
        let mut closed = ocw_worldgen::obstacles::edges_of_ways(&final_graph, &sign_ways.no);
        let dismount = ocw_worldgen::obstacles::edges_of_ways(&final_graph, &sign_ways.dismount);
        let osm_closed = closed.len();
        if !patches.is_empty() {
            closed.extend(patching.closed_edges(&final_graph));
            closed.sort_unstable();
            closed.dedup();
        }
        // The graph knows them too (decision 2026-12-17: closed roads are
        // never a default exit, a route or a start): the OSM ones from
        // their tags already, a patch's closures here.
        if let Some(g) = pkg.graph.as_mut().filter(|_| !closed.is_empty()) {
            let g = std::sync::Arc::make_mut(g);
            for &i in &closed {
                if let Some(e) = g.edges.get_mut(i) {
                    e.bike = ocw_world::graph::BikeAccess::NoBicycles;
                }
            }
        }
        let signs = ocw_worldgen::obstacles::set_bike_signs(&mut pkg, &closed, &dismount);
        if !closed.is_empty() || !dismount.is_empty() {
            let at: Vec<String> = signs
                .iter()
                .take(8)
                .map(|p| {
                    format!(
                        "{:.0},{:.0} facing {:.0}°",
                        p.pos[0],
                        p.pos[1],
                        p.angle.to_degrees()
                    )
                })
                .collect();
            area_report.push(format!(
                "bike signs (OBST): {} no-bicycles at the ends of {} edge(s) closed for bikes ({osm_closed} by OSM, {} by a patch), {} dismount at the ends of {} bicycle=dismount edge(s), at x,z {}{}",
                signs
                    .iter()
                    .filter(|p| p.kind == ocw_world::obstacles::ObstacleKind::NoBikeSign)
                    .count(),
                closed.len(),
                closed.len() - osm_closed,
                signs
                    .iter()
                    .filter(|p| p.kind == ocw_world::obstacles::ObstacleKind::DismountSign)
                    .count(),
                dismount.len(),
                at.join("; "),
                if signs.len() > at.len() { " …" } else { "" }
            ));
        }
    }
    {
        // Place names for the map labels (section PLCE, spec §4.7, §14
        // Phase 16 16A): OSM place=* nodes and areas on the tiles.
        let data = read_places(&src.pbf, &pkg);
        let st = stage("places (PLCE)", || {
            ocw_worldgen::places::add_places(&mut pkg, &data, &proj)
        });
        area_report.push(format!("places (PLCE): {}", st.summary));
        area_report.push(format!("landmarks (LMRK): {}", st.landmark_summary));
    }
    {
        // Road traffic and aerodromes (sections TRFC, AERO, spec 14 Phase
        // 18, 18B / 18C): after the places (in town) and the land use.
        let data = read_traffic_osm(&src.pbf, &pkg);
        let st = stage("traffic (TRFC, AERO)", || {
            ocw_worldgen::traffic::add_traffic(&mut pkg, &osm, &data, &proj)
        });
        area_report.push(format!("traffic (TRFC): {}", st.summary()));
        area_report.push(format!("aerodromes (AERO): {}", st.aero_summary()));
        // A piece: the bus stops and lines, car parks and aerodromes of
        // the whole region, from the roads file (spec 4.7.3 Q7 (C)).
        if let Some(wide) = from_roads.as_ref().and_then(|r| r.package_wide.as_ref()) {
            roads_cmd::copy_package_wide(&mut pkg, wide);
            area_report.push(
                "traffic: bus stops and lines, car parks and aerodromes are the region's (roads file)"
                    .into(),
            );
        }
    }
    // The junction rules and outlines with their places (section JNCT,
    // spec §4.8.8 J2, 4.8.10 W2c (2b-3)), settled when cleaned: the
    // graph's alone (a piece takes the region's from the roads file); and
    // the strips' edges of the package's own tiles (RDGE).
    let index = match &from_roads {
        Some(r) => r.index.clone(),
        None => Some(junctions_of(
            graph,
            &profiled.portals,
            clean,
            &dress.3,
            &mut area_report,
        )),
    };
    if let Some(index) = index
        && let Some(j) = stage("junction sections (RDGE)", || {
            ocw_worldgen::junctions::junction_data_with(&pkg, index)
        })
    {
        area_report.push(junction_summary(&j));
        pkg.junctions = Some(std::sync::Arc::new(j));
    }
    // The ground and the water under the roads as drawn: the rounded
    // corners and the places are known only now.
    let mut settled = ground_marks::Marks::default();
    if clean {
        area_report.extend(stage("settle under the drawn roads", || {
            settle_changed(&mut pkg, &mut settled)
        }));
    }
    // The bridges' railings, abutments, piers and arches against the
    // stored junction surfaces and places (decision 2026-12-20: no wall on
    // a road surface): the bridges were made before them.
    if let Some(line) = clip_bridges_again(&mut pkg) {
        area_report.push(line);
    }
    // The roads' OSM layers (section RLYR): the lamp check's levels (spec
    // 4.6 *Street lamps*, v9.10); a piece has the whole region's.
    pkg.look.road_layers = match from_roads.as_mut() {
        Some(r) => r.road_layers.take(),
        None => pkg
            .graph
            .as_deref()
            .and_then(ocw_worldgen::plan_check::kept_road_layers),
    };
    // Barriers outside the kerb (spec 4.8.10 W2c (5), R10): the OBST lines
    // cut back at the roads and sidewalks as drawn, now that the junctions
    // and places are stored.
    if pkg.obstacles.is_some() {
        area_report.push(cut_barriers(&mut pkg));
    }
    // An official build stops on a patch target that is gone, before the
    // package is written (16H Q7 (a)).
    if strict_patch && let Some(msg) = patch_cmd::strict_failure(&patching.report) {
        patch_cmd::print_report(&patching.report);
        eprintln!("{msg}");
        std::process::exit(1);
    }
    // Water drawn where OSM has land fails the build (spec 4.8.1
    // `water.on_land`, 4.8.10 I10); the package is still written, for the
    // inspection.
    let water_on_land = match inputs.as_ref() {
        Some(i) if !no_areas && clean => {
            water_on_land_failed(&pkg, &i.areas, i.sea.area.as_ref(), &i.lines)
        }
        _ => false,
    };
    // The OSM inputs are done with: free them before the checks.
    drop(water_test);
    drop((inputs, footprints, road_zone, osm));
    if let Some(dir) = out.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // The river ribbons' parts beyond the package's tiles: no tile draws
    // them (spec 4.7.3 Q7 (C): a piece could not make them as the whole
    // region does).
    let off = ocw_worldgen::shore::water_lines_on_tiles(&mut pkg);
    if off > 0 {
        area_report.push(format!(
            "water lines (WATR): {off} parts on tiles outside the package left out"
        ));
    }
    if let Some((plan, kept)) = detail {
        let w = stage("water detail on settled terrain", || {
            plan.bake(&mut pkg, &kept)
        });
        area_report.push(format!(
            "water detail (WDET): {} ponds, {} stream runs ({} spans), {} raw bytes in {} tiles, {} unsolved, retained {:?}",
            w.ponds, w.reaches, w.spans, w.bytes, pkg.look.water_detail.len(), w.unsolved, w.retained
        ));
        area_report.push(w.summary());
        water_detail_list(&pkg, &w, &out);
    }
    // The plants last (spec 4.6.1, decision 2026-12-11, S1), after the
    // detailed water too, which they keep out of: the stored
    // trees (OBST tree cells, planted trees) from the finished package,
    // after the junction surfaces exist and the barriers are cut at the kerb – placed before them, a trunk
    // could stand inside a junction patch (Liechtenstein, 2026-12-11).
    if !no_areas
        && let Some(st) = stage("plants (OBST trees)", || {
            ocw_worldgen::plants::finish(&mut pkg)
        })
    {
        area_report.push(format!(
            "plants (OBST): {} trees in {} tiles, from the finished package",
            st.trees, st.tree_tiles
        ));
    }
    // Every invariant on the finished package, the findings and the
    // quality level beside it (spec 4.8.10 W1).
    stage("invariants, findings", || {
        quality_cmd::finish_build(&pkg, &out)
    });
    let bytes = stage("serialise", || pkg.to_bytes());
    stage("write", || {
        std::fs::write(&out, &bytes).expect("write package")
    });
    settled.note(&out);
    let strips: usize = pkg.tiles.values().map(|t| t.roads.len()).sum();
    println!(
        "{name}: {} tiles ({} m grid), {} road strips from {} edges ({:.0} km), {:.1} MB, {:.1} s (terrain {terrain_s:.1} s)",
        pkg.tiles.len(),
        pkg.spacing_m(),
        strips,
        stats.edges,
        stats.length_km,
        bytes.len() as f64 / 1e6,
        t.elapsed().as_secs_f64()
    );
    for line in area_report {
        println!("{line}");
    }
    print_sections(&bytes);
    if !patches.is_empty() {
        patch_cmd::print_report(&patching.report);
    }
    let adj = graph.adjacency();
    println!(
        "road graph (format OCWPKG02): {} vertices, {} junctions, {} one-way edges, {} dead-end edges",
        graph.vertices.len(),
        adj.iter().filter(|a| a.len() > 2).count(),
        graph
            .edges
            .iter()
            .filter(|e| e.oneway != ocw_world::graph::Oneway::No)
            .count(),
        stats.dead_end_edges
    );
    println!("package: {}", out.display());
    if water_on_land {
        eprintln!("error: {}: water on land (see above)", out.display());
        std::process::exit(1);
    }
}

/// Every stretch of a stream that `package --water-detail` left plain, with
/// its place, length and reason, and the ponds left to the grid because they
/// stand above the ground: `OUT.water-detail.tsv` beside the package.
fn water_detail_list(
    pkg: &ocw_world::WorldPackage,
    r: &ocw_worldgen::water::detail::Report,
    out: &std::path::Path,
) {
    use std::fmt::Write;
    let proj = pkg.projection();
    let mut text = String::from("way\treason\tmetres\tlat\tlon\n");
    for p in &r.list {
        let (lat, lon) = proj.unproject(p.at);
        let way = p.way.map_or("-".into(), |w| w.to_string());
        let _ = writeln!(
            text,
            "{way}\t{:?}\t{:.0}\t{lat:.5}\t{lon:.5}",
            p.why, p.length_m
        );
    }
    for &(id, over, at) in &r.raised_ponds {
        let (lat, lon) = proj.unproject(at);
        let _ = writeln!(
            text,
            "{id}\tpond {over:.1} m above the ground\t0\t{lat:.5}\t{lon:.5}"
        );
    }
    let path = out.with_extension("water-detail.tsv");
    if let Err(e) = std::fs::write(&path, text) {
        eprintln!("{}: {e}", path.display());
    }
}

/// The stage profile of the build (spec §4.7): the table on stdout and,
/// with `--profile FILE`, the JSON.
fn print_stage_profile(json: Option<&std::path::Path>) {
    let stages = ocw_worldgen::stages::stages();
    let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    println!(
        "build profile ({threads} threads):\n{}",
        ocw_worldgen::stages::report(&stages, threads)
    );
    if let Some(path) = json
        && let Err(e) = std::fs::write(path, ocw_worldgen::stages::json(&stages, threads))
    {
        eprintln!("{}: {e}", path.display());
    }
}

/// The OSM `roof:colour` of the footprint containing a point (spec §14
/// Phase 8 T3: it wins over the orthophoto), from the extracts' buildings.
struct OsmRoofColours {
    cell: f64,
    index: std::collections::HashMap<(i64, i64), Vec<usize>>,
    rings: Vec<(Vec<[f64; 2]>, [u8; 3])>,
}

impl OsmRoofColours {
    fn read(pbfs: &[PathBuf], pkg: &ocw_world::WorldPackage) -> Self {
        let mut out = Self {
            cell: 100.0,
            index: Default::default(),
            rings: Vec::new(),
        };
        if pbfs.is_empty() {
            return out;
        }
        let proj = pkg.projection();
        let size = f64::from(pkg.tile_size_m);
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for k in pkg.tiles.keys() {
            let o = k.origin(size);
            lo = [lo[0].min(o[0]), lo[1].min(o[1])];
            hi = [hi[0].max(o[0] + size), hi[1].max(o[1] + size)];
        }
        let (n, w) = proj.unproject(lo);
        let (s, e) = proj.unproject(hi);
        let bounds = (s.min(n), w.min(e), s.max(n), w.max(e));
        let mut data =
            ocw_worldgen::areas::AreaData::read_pbfs_near(pbfs, bounds).unwrap_or_else(|e| {
                eprintln!("{e}");
                std::process::exit(1);
            });
        data.retain_near(bounds);
        for fp in ocw_worldgen::buildings::footprints(&data, &proj) {
            let Some(rgb) = fp
                .tags
                .get("roof:colour")
                .or_else(|| fp.tags.get("roof:color"))
                .and_then(|v| ocw_worldgen::calibrate::parse_colour(v))
            else {
                continue;
            };
            let i = out.rings.len();
            let (mut a, mut b) = ([f64::MAX; 2], [f64::MIN; 2]);
            for p in &fp.outer {
                a = [a[0].min(p[0]), a[1].min(p[1])];
                b = [b[0].max(p[0]), b[1].max(p[1])];
            }
            for cx in (a[0] / out.cell).floor() as i64..=(b[0] / out.cell).floor() as i64 {
                for cz in (a[1] / out.cell).floor() as i64..=(b[1] / out.cell).floor() as i64 {
                    out.index.entry((cx, cz)).or_default().push(i);
                }
            }
            out.rings.push((fp.outer, rgb));
        }
        out
    }

    fn at(&self, p: [f64; 2]) -> Option<[u8; 3]> {
        let k = (
            (p[0] / self.cell).floor() as i64,
            (p[1] / self.cell).floor() as i64,
        );
        self.index.get(&k)?.iter().find_map(|&i| {
            let (ring, rgb) = &self.rings[i];
            ocw_worldgen::areas::inside_rings(p, std::slice::from_ref(ring)).then_some(*rgb)
        })
    }
}

/// `world-builder calibrate` (spec §14 Phase 8 T3).
fn calibrate(
    world: &std::path::Path,
    imagery: &std::path::Path,
    pbf: &[PathBuf],
    (season_cells, corridor): (u32, ocw_worldgen::corridor::CorridorOptions),
    forest: Option<(&std::path::Path, u32)>,
    out: Option<PathBuf>,
    key: Option<&ocw_world::manifest::SigningKeyPair>,
) {
    let t = Instant::now();
    let mut pkg = stage("read package", || read_package(world));
    let before = std::fs::metadata(world).map_or(0, |m| m.len());
    let img = stage("load imagery", || {
        ocw_worldgen::imagery::Imagery::load(imagery).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    });
    if img.is_empty() {
        eprintln!(
            "{}: no imagery (run scripts/fetch-imagery.sh)",
            imagery.display()
        );
        std::process::exit(1);
    }
    for o in &img.ortho {
        println!(
            "orthophoto: {} ({}, {} m/px, {} cells of {} m)",
            o.meta.name,
            o.meta.licence,
            o.pixel_m,
            o.cells.len(),
            o.cell_m
        );
    }
    if let Some(s) = &img.seasonal {
        let seasons: Vec<String> = s
            .composites
            .iter()
            .map(|c| format!("{} ({} scenes)", c.0.season.name(), c.0.scenes))
            .collect();
        println!(
            "seasonal: {} ({} m/px, {} × {}): {}",
            s.meta.name,
            s.pixel_m,
            s.width,
            s.height,
            seasons.join(", ")
        );
    }
    let roofs = stage("OSM roof colours", || OsmRoofColours::read(pbf, &pkg));
    println!("OSM roof:colour: {} footprints", roofs.rings.len());
    let osm = |p: [f64; 2]| roofs.at(p);
    let stats = stage("calibrate (PALT, ROOF, SEAS)", || {
        ocw_worldgen::calibrate::calibrate(
            &mut pkg,
            &img,
            &osm,
            ocw_worldgen::calibrate::CalibrateOptions {
                season_cells,
                threads: 0,
            },
        )
    });
    for e in stats.errors.iter().take(10) {
        eprintln!("warning: {e}");
    }
    if stats.errors.len() > 10 {
        eprintln!("warning: … {} more imagery errors", stats.errors.len() - 10);
    }
    println!("palette (PALT):");
    for (k, rgb, n) in &stats.palette {
        println!(
            "  {k:?}: #{:02x}{:02x}{:02x} ({n} px)",
            rgb[0], rgb[1], rgb[2]
        );
    }
    println!(
        "roofs (ROOF): {} buildings, {} from the orthophoto, {} from OSM roof:colour, {} without",
        stats.buildings, stats.roofs_ortho, stats.roofs_osm, stats.roofs_none
    );
    if stats.season_tiles > 0 {
        println!(
            "seasons (SEAS): {} tiles × {} maps of {season_cells}², {:.2} MB ({:.1} KB per tile), {} cells filled, {} tiles outside the composites",
            stats.season_tiles,
            pkg.look.seasons.as_ref().map_or(0, |s| s.seasons.len()),
            stats.season_bytes as f64 / 1e6,
            stats.season_bytes as f64 / 1e3 / stats.season_tiles as f64,
            stats.season_filled,
            stats.season_tiles_outside
        );
    }
    if corridor.half_width_m > 0.0 && !img.ortho.is_empty() {
        let c = stage("orthophoto corridor (ORTC)", || {
            ocw_worldgen::corridor::cut_corridor(&mut pkg, &img, corridor)
        });
        for e in c.errors.iter().take(10) {
            eprintln!("warning: {e}");
        }
        println!(
            "corridor (ORTC): ±{} m at {} m/px, JPEG q{}: {} tiles, {} chunks, {:.1} Mpx, images {:.2} MB ({:.2} bits per px), weights {:.2} MB",
            corridor.half_width_m,
            c.pixel_m,
            corridor.quality,
            c.tiles,
            c.chunks,
            c.pixels as f64 / 1e6,
            c.image_bytes as f64 / 1e6,
            8.0 * c.image_bytes as f64 / c.pixels.max(1) as f64,
            c.weight_bytes as f64 / 1e6
        );
    } else {
        pkg.look.ortho = None;
    }
    if let Some((dir, cells)) = forest {
        add_forest(&mut pkg, dir, cells);
    }
    let path = out.unwrap_or_else(|| world.to_path_buf());
    let bytes = stage("serialise", || pkg.to_bytes());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    stage("write", || {
        std::fs::write(&path, &bytes).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        })
    });
    print_sections(&bytes);
    println!(
        "{}: {:.1} MB -> {:.1} MB ({:+.1} MB, {:+.1} %), {:.1} s",
        path.display(),
        before as f64 / 1e6,
        bytes.len() as f64 / 1e6,
        (bytes.len() as f64 - before as f64) / 1e6,
        100.0 * (bytes.len() as f64 - before as f64) / before.max(1) as f64,
        t.elapsed().as_secs_f64()
    );
    // The manifest gets the new hash and the imagery's notices.
    if path != world {
        dist::carry_manifest(world, &path);
    }
    let m = stage("manifest + hash", || {
        dist::write_manifest(
            &path,
            &dist::ManifestArgs {
                id: None,
                name: None,
                version: None,
                dem_attribution: Vec::new(),
                patches: None,
            },
            key,
        )
    });
    for a in &m.manifest.attribution {
        println!("  credit: {} ({})", a.source, a.licence);
    }
}

/// Measures the forest of `pkg` in the rasters of `dir` (section FRST,
/// spec §14 Phase 8 T3) and renews the tree cells of OBST, which follow
/// the measured density.
fn add_forest(pkg: &mut ocw_world::WorldPackage, dir: &std::path::Path, cells: u32) {
    let raster = stage("load forest rasters", || {
        ocw_worldgen::forest::ForestRaster::load(dir).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    });
    for s in &raster.sources {
        println!(
            "forest: {} ({}, {} m/px)",
            s.name, s.licence, raster.pixel_m
        );
    }
    let st = stage("forest (FRST)", || {
        ocw_worldgen::forest::add_forest(pkg, &raster, cells)
    });
    println!(
        "forest (FRST): {} tiles × {cells}² cells ({} m), {} cells with data, mean tree cover {:.0} %, broadleaved {}, {:.2} MB ({:.1} KB per tile), {} tiles outside the rasters",
        st.tiles,
        f64::from(pkg.tile_size_m) / f64::from(cells),
        st.cells,
        100.0 * st.mean_density,
        st.broadleaf_share
            .map_or("-".to_string(), |b| format!("{:.0} %", 100.0 * b)),
        st.bytes as f64 / 1e6,
        st.bytes as f64 / 1e3 / st.tiles.max(1) as f64,
        st.tiles_outside
    );
    if let Some(o) = stage("obstacles: trees (OBST)", || {
        ocw_worldgen::obstacles::refresh_trees(pkg)
    }) {
        println!(
            "obstacles (OBST): {} trees in {} tiles by the measured density",
            o.trees, o.tree_tiles
        );
    }
}

/// `world-builder forest` (spec §14 Phase 8 T3).
fn forest(
    world: &std::path::Path,
    dir: &std::path::Path,
    cells: u32,
    out: Option<PathBuf>,
    key: Option<&ocw_world::manifest::SigningKeyPair>,
) {
    let t = Instant::now();
    let mut pkg = stage("read package", || read_package(world));
    let before = std::fs::metadata(world).map_or(0, |m| m.len());
    add_forest(&mut pkg, dir, cells);
    let path = out.unwrap_or_else(|| world.to_path_buf());
    let bytes = stage("serialise", || pkg.to_bytes());
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    stage("write", || {
        std::fs::write(&path, &bytes).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        })
    });
    print_sections(&bytes);
    println!(
        "{}: {:.1} MB -> {:.1} MB ({:+.2} MB), {:.1} s",
        path.display(),
        before as f64 / 1e6,
        bytes.len() as f64 / 1e6,
        (bytes.len() as f64 - before as f64) / 1e6,
        t.elapsed().as_secs_f64()
    );
    if path != world {
        dist::carry_manifest(world, &path);
    }
    let m = stage("manifest + hash", || {
        dist::write_manifest(
            &path,
            &dist::ManifestArgs {
                id: None,
                name: None,
                version: None,
                dem_attribution: Vec::new(),
                patches: None,
            },
            key,
        )
    });
    for a in &m.manifest.attribution {
        println!("  credit: {} ({})", a.source, a.licence);
    }
}

/// The package's box in latitude / longitude (south, west, north, east),
/// from its region or its tiles, grown by `margin_m`.
fn package_box(pkg: &ocw_world::WorldPackage, margin_m: f64) -> (f64, f64, f64, f64) {
    if let Some(r) = &pkg.region {
        let m = margin_m / 111_000.0;
        let ml = m / r.south.to_radians().cos().max(0.1);
        return (r.south - m, r.west - ml, r.north + m, r.east + ml);
    }
    let proj = pkg.projection();
    let size = f64::from(pkg.tile_size_m);
    let (mut s, mut w, mut n, mut e) = (90.0f64, 180.0f64, -90.0f64, -180.0f64);
    for k in pkg.tiles.keys() {
        let o = k.origin(size);
        for p in [
            [o[0] - margin_m, o[1] - margin_m],
            [o[0] + size + margin_m, o[1] + size + margin_m],
        ] {
            let (lat, lon) = proj.unproject(p);
            s = s.min(lat);
            n = n.max(lat);
            w = w.min(lon);
            e = e.max(lon);
        }
    }
    (s, w, n, e)
}

/// The OSM barriers of the extracts near the package.
/// `world-builder vegetation`: the section VEGE (spec §14 Phase 8 T8).
/// The road length per OSM smoothness value of a package (km and share):
/// how much is tagged and how much the renderer estimates.
fn smoothness_report(pkg: &ocw_world::WorldPackage) -> Vec<String> {
    let lengths = ocw_world::road_condition::smoothness_lengths(
        pkg.tiles.values().map(|t| t.roads.as_slice()),
    );
    let total: f64 = lengths.iter().map(|l| l.1).sum::<f64>().max(1e-9);
    let tagged = total - lengths[0].1;
    let mut out = vec![format!(
        "road condition: {:.1} km of road, smoothness tagged on {:.1} km ({:.1} %), estimated on {:.1} km ({:.1} %)",
        total / 1000.0,
        tagged / 1000.0,
        100.0 * tagged / total,
        lengths[0].1 / 1000.0,
        100.0 * lengths[0].1 / total
    )];
    for (s, m) in lengths {
        out.push(format!(
            "  smoothness {:<14} {:>9.1} km {:>6.2} %",
            s.name(),
            m / 1000.0,
            100.0 * m / total
        ));
    }
    out
}

fn condition(
    world: &std::path::Path,
    pbf: &[PathBuf],
    out: Option<PathBuf>,
    key: Option<&ocw_world::manifest::SigningKeyPair>,
) {
    let t = Instant::now();
    let mut pkg = stage("read package", || read_package(world));
    if pbf.is_empty() {
        for l in smoothness_report(&pkg) {
            println!("{l}");
        }
        return;
    }
    let before = std::fs::metadata(world).map_or(0, |m| m.len());
    let Some(graph) = pkg.graph.clone() else {
        eprintln!("{}: no road graph", world.display());
        std::process::exit(1);
    };
    let osm = stage("read PBF highways", || {
        OsmData::read_pbfs(pbf).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    });
    let ways = ocw_worldgen::filter::way_conditions(&osm);
    let (known, unmatched) = stage("road condition (RCND)", || {
        ocw_worldgen::package::apply_road_condition(&mut pkg, &graph, |e| {
            ways.get(&e.osm_way).copied().unwrap_or_default()
        })
    });
    println!(
        "road condition (RCND): {known} strips with OSM smoothness / tracktype / surface, {unmatched} strips not matched to an edge"
    );
    for l in smoothness_report(&pkg) {
        println!("{l}");
    }
    let path = out.unwrap_or_else(|| world.to_path_buf());
    let bytes = stage("serialise", || pkg.to_bytes());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    stage("write", || {
        std::fs::write(&path, &bytes).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        })
    });
    print_sections(&bytes);
    println!(
        "{}: {:.1} MB -> {:.1} MB ({:+.3} MB), {:.1} s",
        path.display(),
        before as f64 / 1e6,
        bytes.len() as f64 / 1e6,
        (bytes.len() as f64 - before as f64) / 1e6,
        t.elapsed().as_secs_f64()
    );
    if path != world {
        dist::carry_manifest(world, &path);
    }
    stage("manifest + hash", || {
        dist::write_manifest(
            &path,
            &dist::ManifestArgs {
                id: None,
                name: None,
                version: None,
                dem_attribution: Vec::new(),
                patches: None,
            },
            key,
        )
    });
}

fn vegetation(
    world: &std::path::Path,
    pbf: &[PathBuf],
    crops: Option<&std::path::Path>,
    out: Option<PathBuf>,
    key: Option<&ocw_world::manifest::SigningKeyPair>,
) {
    let t = Instant::now();
    let mut pkg = stage("read package", || read_package(world));
    let before = std::fs::metadata(world).map_or(0, |m| m.len());
    let bounds = package_box(&pkg, 100.0);
    let mut areas = stage("read PBF areas", || {
        ocw_worldgen::areas::AreaData::read_pbfs_near(pbf, bounds).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    });
    stage("retain near", || areas.retain_near(bounds));
    let mut trees = stage("read PBF trees", || {
        ocw_worldgen::vegetation::TreeData::read_pbfs(pbf).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    });
    trees.retain_near(bounds);
    let proj = pkg.projection();
    let raster = crops.map(|dir| {
        stage("read crop map", || {
            ocw_worldgen::vegetation::CropRaster::load(dir).unwrap_or_else(|e| {
                eprintln!("{e}");
                std::process::exit(1);
            })
        })
    });
    let st = stage("vegetation (VEGE)", || {
        ocw_worldgen::vegetation::add_vegetation(&mut pkg, &areas, &trees, &proj, raster.as_ref())
    });
    println!("vegetation (VEGE): {}", st.summary());
    // Where to look (scenes, checks): `--start X,Z` for free ride.
    for s in stage("vegetation spots", || ocw_worldgen::vegetation::spots(&pkg)) {
        println!(
            "spot {:<20} --start {:.0},{:.0}  ({:.0} m, {} of 81 cells)",
            s.name, s.at[0], s.at[1], s.alt_m, s.score
        );
    }
    if let Some(o) = &pkg.obstacles {
        let (by, trees) = o.counts();
        println!(
            "obstacles (OBST) renewed: {trees} grid trees, {} planted trees",
            by.get(&ocw_world::obstacles::ObstacleKind::PlantedTree)
                .copied()
                .unwrap_or(0)
        );
    }
    let path = out.unwrap_or_else(|| world.to_path_buf());
    // The post-step's invariants (spec 4.8.10 W1).
    quality_cmd::after_post_step("vegetation", &pkg);
    let bytes = stage("serialise", || pkg.to_bytes());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    stage("write", || {
        std::fs::write(&path, &bytes).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        })
    });
    print_sections(&bytes);
    println!(
        "{}: {:.1} MB -> {:.1} MB ({:+.2} MB), {:.1} s",
        path.display(),
        before as f64 / 1e6,
        bytes.len() as f64 / 1e6,
        (bytes.len() as f64 - before as f64) / 1e6,
        t.elapsed().as_secs_f64()
    );
    if path != world {
        dist::carry_manifest(world, &path);
    }
    stage("manifest + hash", || {
        dist::write_manifest(
            &path,
            &dist::ManifestArgs {
                id: None,
                name: None,
                version: None,
                dem_attribution: Vec::new(),
                patches: None,
            },
            key,
        )
    });
}

fn read_barriers(
    pbf: &[PathBuf],
    pkg: &ocw_world::WorldPackage,
) -> ocw_worldgen::obstacles::BarrierData {
    let mut d = stage("read PBF barriers", || {
        ocw_worldgen::obstacles::BarrierData::read_pbfs(pbf).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    });
    stage("retain near", || d.retain_near(package_box(pkg, 100.0)));
    d
}

fn read_places(pbf: &[PathBuf], pkg: &ocw_world::WorldPackage) -> ocw_worldgen::places::PlaceData {
    let mut d = stage("read PBF places", || {
        ocw_worldgen::places::PlaceData::read_pbfs(pbf).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    });
    stage("retain near", || d.retain_near(package_box(pkg, 100.0)));
    d
}

fn read_traffic_osm(
    pbf: &[PathBuf],
    pkg: &ocw_world::WorldPackage,
) -> ocw_worldgen::traffic::TrafficOsm {
    let mut d = stage("read PBF traffic", || {
        ocw_worldgen::traffic::TrafficOsm::read_pbfs(pbf).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    });
    stage("retain near", || d.retain_near(package_box(pkg, 2000.0)));
    d
}

/// `world-builder traffic` (spec 14 Phase 18, 18E T2): the sections TRFC
/// and AERO into a built package; every other section stays as it is.
fn traffic(
    world: &std::path::Path,
    pbf: &[PathBuf],
    out: Option<PathBuf>,
    key: Option<&ocw_world::manifest::SigningKeyPair>,
) {
    let t = Instant::now();
    let mut pkg = stage("read package", || read_package(world));
    let before = std::fs::metadata(world).map_or(0, |m| m.len());
    let mut osm = stage("read PBF roads", || {
        OsmData::read_pbfs(pbf).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    });
    stage("retain near", || osm.retain_near(package_box(&pkg, 2000.0)));
    let data = read_traffic_osm(pbf, &pkg);
    let proj = pkg.projection();
    let st = stage("traffic (TRFC, AERO)", || {
        ocw_worldgen::traffic::add_traffic(&mut pkg, &osm, &data, &proj)
    });
    println!("traffic (TRFC): {}", st.summary());
    println!("aerodromes (AERO): {}", st.aero_summary());
    if let Some(a) = &pkg.aero {
        for d in &a.aerodromes {
            println!(
                "  {} {} ({:?}{}) at {:.0},{:.0}",
                if d.icao.is_empty() { "----" } else { &d.icao },
                if d.name.is_empty() {
                    "(no name)"
                } else {
                    &d.name
                },
                d.kind,
                if d.outside { ", outside" } else { "" },
                d.pos[0],
                d.pos[1]
            );
        }
    }
    if let (Some(t), Some(g)) = (&pkg.traffic, &pkg.graph) {
        print!("{}", speed_report(&t.speed_coverage(g)));
    }
    let path = out.unwrap_or_else(|| world.to_path_buf());
    let bytes = stage("serialise", || pkg.to_bytes());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    stage("write", || {
        std::fs::write(&path, &bytes).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        })
    });
    print_sections(&bytes);
    println!(
        "{}: {:.1} MB -> {:.1} MB ({:+.3} MB), {:.1} s",
        path.display(),
        before as f64 / 1e6,
        bytes.len() as f64 / 1e6,
        (bytes.len() as f64 - before as f64) / 1e6,
        t.elapsed().as_secs_f64()
    );
    if path != world {
        dist::carry_manifest(world, &path);
    }
    stage("manifest + hash", || {
        dist::write_manifest(
            &path,
            &dist::ManifestArgs {
                id: None,
                name: None,
                version: None,
                dem_attribution: Vec::new(),
                patches: None,
            },
            key,
        )
    });
}

/// The roads without speed data (spec 18E T2: `world-builder lint`).
fn speed_report(c: &ocw_world::traffic::SpeedCoverage) -> String {
    let total = c.total();
    let pct = |a: f64, b: f64| if b > 0.0 { 100.0 * a / b } else { 0.0 };
    let mut s = format!(
        "traffic.speed: {} of {} motor road edges without speed data ({:.0} of {:.0} km, {:.1} %): the implied limit is used\n",
        total.unmapped_edges,
        total.edges,
        total.unmapped_km,
        total.km,
        pct(total.unmapped_km, total.km)
    );
    for (class, r) in &c.by_class {
        s.push_str(&format!(
            "  {class:?}: {} of {} edges, {:.1} of {:.1} km ({:.0} %) without speed data\n",
            r.unmapped_edges,
            r.edges,
            r.unmapped_km,
            r.km,
            pct(r.unmapped_km, r.km)
        ));
    }
    if c.missing_edges > 0 {
        s.push_str(&format!(
            "  {} graph edges have no TRFC record (the implied rules by class)\n",
            c.missing_edges
        ));
    }
    s
}

/// `world-builder places` (spec 4.7, 14 Phase 16 16A): the sections
/// PLCE and LMRK into a built package; every other section stays as it is.
fn places(
    world: &std::path::Path,
    pbf: &[PathBuf],
    out: Option<PathBuf>,
    key: Option<&ocw_world::manifest::SigningKeyPair>,
) {
    let t = Instant::now();
    let mut pkg = stage("read package", || read_package(world));
    let before = std::fs::metadata(world).map_or(0, |m| m.len());
    let data = read_places(pbf, &pkg);
    let proj = pkg.projection();
    let st = stage("places (PLCE)", || {
        ocw_worldgen::places::add_places(&mut pkg, &data, &proj)
    });
    println!("places (PLCE): {}", st.summary);
    println!("landmarks (LMRK): {}", st.landmark_summary);
    if let Some(p) = &pkg.places {
        for kind in ocw_world::landmarks::LandmarkKind::ALL {
            for l in p.landmarks.iter().filter(|l| l.kind == kind).take(6) {
                println!(
                    "  {} {} ({}) at {:.0},{:.0}",
                    kind.word(),
                    if l.name.is_empty() {
                        "(no name)"
                    } else {
                        &l.name
                    },
                    l.ele_text().unwrap_or_else(|| "no ele".into())
                        + if l.ele_from_terrain { ", terrain" } else { "" },
                    l.pos[0],
                    l.pos[1]
                );
            }
        }
    }
    if let Some(p) = &pkg.places {
        for place in p.places.iter().take(12) {
            println!(
                "  {} ({}, rank {}{}) at {:.0},{:.0}",
                place.name,
                place.kind.osm(),
                place.rank,
                place
                    .population
                    .map_or(String::new(), |n| format!(", {n} inhabitants")),
                place.pos[0],
                place.pos[1]
            );
        }
    }
    let path = out.unwrap_or_else(|| world.to_path_buf());
    let bytes = stage("serialise", || pkg.to_bytes());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    stage("write", || {
        std::fs::write(&path, &bytes).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        })
    });
    print_sections(&bytes);
    println!(
        "{}: {:.1} MB -> {:.1} MB ({:+.3} MB), {:.1} s",
        path.display(),
        before as f64 / 1e6,
        bytes.len() as f64 / 1e6,
        (bytes.len() as f64 - before as f64) / 1e6,
        t.elapsed().as_secs_f64()
    );
    if path != world {
        dist::carry_manifest(world, &path);
    }
    stage("manifest + hash", || {
        dist::write_manifest(
            &path,
            &dist::ManifestArgs {
                id: None,
                name: None,
                version: None,
                dem_attribution: Vec::new(),
                patches: None,
            },
            key,
        )
    });
}

/// `world-builder junctions` (spec §4.8.8 J2): an existing package's
/// junctions baked in – kinks across junctions rounded, profiles and strips
/// reconciled with the junction surfaces, the terrain settled under them,
/// sections JNCT and RDGE; everything else as it was.
/// `world-builder junctions --plan-only` (spec 4.8.10 W2): the junction
/// sections of the road surface plan for the package's graph as it is.
fn junction_plan(
    world: &std::path::Path,
    out: Option<PathBuf>,
    key: Option<&ocw_world::manifest::SigningKeyPair>,
    report_only: bool,
) {
    use ocw_worldgen::junctions as j;
    let mut pkg = stage("read package", || read_package(world));
    let before = std::fs::metadata(world).map_or(0, |m| m.len());
    let Some(g) = pkg.graph.clone() else {
        eprintln!("{}: no road graph", world.display());
        std::process::exit(1);
    };
    let was = pkg
        .junctions
        .as_ref()
        .and_then(|d| d.index_for(&g))
        .map(|i| (i.patches(), i.settled()));
    stage("painted crossings", || j::keep_crossings(Some(&pkg), &g));
    let settled = was.is_some_and(|w| w.1);
    let Some(data) = stage("junction sections (JNCT, RDGE)", || {
        j::junction_data(&pkg, settled)
    }) else {
        eprintln!("{}: no junction sections", world.display());
        std::process::exit(1);
    };
    let js = j::junction_set(&g);
    let plan = stage("the plan", || {
        ocw_world::junction::plan::SurfacePlan::of(&g, &js)
    });
    let by_plan = plan.surfaces.iter().filter(|s| s.by_plan).count();
    println!(
        "plan (4.8.10 W2): {} junction surfaces ({} stored before), {by_plan} of them made by the plan; {} junctions that need a surface without one",
        plan.surfaces.len(),
        was.map_or(0, |w| w.0),
        plan.without.len()
    );
    let mut why: std::collections::BTreeMap<&str, usize> = Default::default();
    for (_, w) in &plan.without {
        *why.entry(w).or_default() += 1;
    }
    for (w, n) in &why {
        println!("plan:   {n} {w}");
    }
    for (v, w) in plan.without.iter().take(40) {
        let q = g.vertices[*v as usize];
        // Its roads: class, width, length and direction (degrees).
        let roads: Vec<String> = js
            .edges_at(*v as usize)
            .iter()
            .map(|&ei| {
                let e = &g.edges[ei];
                let p = &e.points;
                let d = if e.from.0 == *v {
                    [p[1][0] - p[0][0], p[1][1] - p[0][1]]
                } else {
                    let n = p.len();
                    [p[n - 2][0] - p[n - 1][0], p[n - 2][1] - p[n - 1][1]]
                };
                format!(
                    "w{} {:?} {:.1} m wide {:.1} m long at {:.0}°",
                    e.osm_way,
                    e.class,
                    e.width_m,
                    e.length_m(),
                    d[1].atan2(d[0]).to_degrees()
                )
            })
            .collect();
        println!(
            "plan:   vertex {v} at {:.1},{:.1}: {w} – {}",
            q[0],
            q[1],
            roads.join("; ")
        );
    }
    println!("{}", junction_summary(&data));
    if report_only {
        return;
    }
    pkg.junctions = Some(std::sync::Arc::new(data));
    if let Some(line) = clip_bridges_again(&mut pkg) {
        println!("{line}");
    }
    let path = out.unwrap_or_else(|| world.to_path_buf());
    let bytes = stage("serialise", || pkg.to_bytes());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    stage("write", || {
        std::fs::write(&path, &bytes).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        })
    });
    print_sections(&bytes);
    println!(
        "plan: wrote {} ({:.1} MB, was {:.1} MB)",
        path.display(),
        bytes.len() as f64 / 1e6,
        before as f64 / 1e6
    );
    if path != world {
        dist::carry_manifest(world, &path);
    }
    stage("manifest + hash", || {
        dist::write_manifest(
            &path,
            &dist::ManifestArgs {
                id: None,
                name: None,
                version: None,
                dem_attribution: Vec::new(),
                patches: None,
            },
            key,
        )
    });
}

fn junctions(
    world: &std::path::Path,
    out: Option<PathBuf>,
    pbf: &[PathBuf],
    key: Option<&ocw_world::manifest::SigningKeyPair>,
    legacy: bool,
) {
    use ocw_worldgen::junctions as j;
    let t = Instant::now();
    let mut pkg = stage("read package", || read_package(world));
    let before = std::fs::metadata(world).map_or(0, |m| m.len());
    let Some(g0) = pkg.graph.clone() else {
        eprintln!("{}: no road graph", world.display());
        std::process::exit(1);
    };
    // The painted crossings stay where OSM has them: no cluster or longer
    // mouth swallows one (spec 4.8.8 J9).
    stage("painted crossings", || j::keep_crossings(Some(&pkg), &g0));
    // The bridge decks stay as planned (their spans along their edges).
    let decks = stage("bridge decks", || j::bridge_spans(&pkg, &g0));
    let mut g = (*g0).clone();
    let (kinks, rs) = stage("junction surfaces", || {
        let kinks = j::smooth_through_kinks(&mut g);
        let keep = |e: usize, s: f64| {
            !decks
                .iter()
                .any(|d| d.0 == e && s >= d.1 - 1.0 && s <= d.2 + 1.0)
        };
        (kinks, j::reconcile_profiles(&mut g, &keep))
    });
    print_reconcile(kinks, &rs);
    if let Some(e) = g.edges.get(rs.residual_at.0) {
        let js = j::junction_set(&g);
        let kind = |r: Option<ocw_world::junction::EndRule<'_>>| match r {
            Some(ocw_world::junction::EndRule::Patch(p, i)) => format!(
                "patch at v{} ({} members, through {:?}, arm {i}: mouth {:.1} corner {})",
                p.vertex,
                p.members.len(),
                p.through,
                p.arms[i].mouth_m,
                p.arms[i].has_corner()
            ),
            Some(ocw_world::junction::EndRule::Inside(p)) => {
                format!("inside the cluster at v{}", p.vertex)
            }
            Some(ocw_world::junction::EndRule::Mitre(..)) => "mitre".into(),
            None => "none".into(),
        };
        let [a, b] = js.ends(&g, rs.residual_at.0);
        println!(
            "junctions: that edge: w{} {:?} {:.1} m from v{} at {:?} ({}) to v{} ({})",
            e.osm_way,
            e.class,
            e.length_m(),
            e.from.0,
            e.points[0],
            kind(a),
            e.to.0,
            kind(b)
        );
    }
    let edges = stage("strip edges", || {
        ocw_world::junction::section::strip_edges_of(&pkg, &g0)
    });
    let moved = stage("strip heights", || {
        j::reheight_strips(&mut pkg, &g0, &g, &edges)
    });
    let changed = g0
        .edges
        .iter()
        .zip(&g.edges)
        .filter(|(a, b)| a.profile != b.profile)
        .count();
    println!("junctions: {changed} road profiles changed, {moved} strip points moved");
    if !legacy {
        // The roads are made once (spec 4.8.10 Q2 (b)): measured only.
        println!(
            "junctions: nothing written – road heights come from the build's height solve (spec 4.8.10 B3); --legacy rewrites an old package"
        );
        return;
    }
    pkg.graph = Some(g.into());
    let ts = Instant::now();
    let ss = stage("settle terrain under roads", || settle_junctions(&mut pkg));
    println!(
        "clean: terrain settled under roads and junction surfaces: {} samples poked through, {} vertices lowered (up to {:.2} m); {:.1} s",
        ss.violations,
        ss.vertices_lowered,
        ss.max_lowered_m,
        ts.elapsed().as_secs_f64()
    );
    if let Some(mut data) = stage("junction sections (JNCT, RDGE)", || {
        j::junction_data(&pkg, true)
    }) {
        if !pbf.is_empty()
            && let Some(g) = pkg.graph.as_ref()
        {
            let nodes = stage("read PBF mini-roundabouts", || {
                ocw_worldgen::mini_roundabouts::read_pbfs(pbf).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            let proj = pkg.projection();
            let (south, west, north, east) = package_box(&pkg, 10.0);
            let near: Vec<(i64, f64, f64)> = nodes
                .into_iter()
                .filter(|n| n.1 >= south && n.1 <= north && n.2 >= west && n.2 <= east)
                .collect();
            let m = ocw_worldgen::mini_roundabouts::match_vertices(g, &proj, &near);
            println!(
                "junctions (JMRB): {} mini-roundabouts in OSM near the package, {} at a junction vertex",
                near.len(),
                m.vertices.len()
            );
            for &v in m.vertices.iter().take(5) {
                let q = g.vertices[v as usize];
                println!("junctions (JMRB):   vertex {v} at {:.1},{:.1}", q[0], q[1]);
            }
            data.mini_roundabouts = Some(m);
        }
        if let Some(g) = pkg.graph.as_ref() {
            // J3's clusters and forks, with a few examples.
            let js = j::junction_set(g);
            let (mut clusters, mut members, mut forks) = (0, 0, 0);
            let mut ex = Vec::new();
            for v in 0..g.vertices.len() {
                let Some(p) = js.own_patch(g, v) else {
                    continue;
                };
                if p.members.len() > 1 {
                    clusters += 1;
                    members += p.members.len();
                    if ex.len() < 6 {
                        ex.push(format!(
                            "{} vertices at {:.1},{:.1}",
                            p.members.len(),
                            p.centre[0],
                            p.centre[2]
                        ));
                    }
                }
                if p.arms
                    .iter()
                    .any(|a| a.mouth_m > ocw_world::junction::MAX_MOUTH_M)
                {
                    forks += 1;
                }
            }
            println!(
                "junctions (J3): {clusters} clusters of {members} vertices (e.g. {}); {forks} patches with a mouth beyond 25 m (forks)",
                ex.join("; ")
            );
        }
        println!("{}", junction_summary(&data));
        pkg.junctions = Some(std::sync::Arc::new(data));
        if let Some(line) = clip_bridges_again(&mut pkg) {
            println!("{line}");
        }
    }
    let lines = stage("settle under the drawn roads", || {
        settle_under_drawn_roads(&mut pkg)
    });
    lines.iter().for_each(|l| println!("{l}"));
    let path = out.unwrap_or_else(|| world.to_path_buf());
    // The post-step's invariants (spec 4.8.10 W1).
    quality_cmd::after_post_step("junctions", &pkg);
    let bytes = stage("serialise", || pkg.to_bytes());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    stage("write", || {
        std::fs::write(&path, &bytes).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        })
    });
    print_sections(&bytes);
    println!(
        "{}: {:.1} MB -> {:.1} MB ({:+.3} MB), {:.1} s",
        path.display(),
        before as f64 / 1e6,
        bytes.len() as f64 / 1e6,
        (bytes.len() as f64 - before as f64) / 1e6,
        t.elapsed().as_secs_f64()
    );
    if path != world {
        dist::carry_manifest(world, &path);
    }
    stage("manifest + hash", || {
        dist::write_manifest(
            &path,
            &dist::ManifestArgs {
                id: None,
                name: None,
                version: None,
                dem_attribution: Vec::new(),
                patches: None,
            },
            key,
        )
    });
}

/// The build log's line of a terrain smoothing.
fn smooth_report(
    st: &ocw_worldgen::terrain_smooth::SmoothStats,
    ss: &ocw_worldgen::clean::SettleStats,
) -> String {
    format!(
        "clean: terrain smoothed off the roads: {} of {} grid vertices changed ({} kept: roads, junction surfaces, water, buildings; {} at the largest change), max {:.3} m, mean {:.4} m over all ({:.4} m over the changed, signed {:+.4} m); settled again: {} vertices lowered (up to {:.2} m)",
        st.changed,
        st.vertices,
        st.kept,
        st.capped,
        st.max_change_m,
        st.mean_change_m,
        st.mean_changed_m,
        st.mean_signed_m,
        ss.vertices_lowered,
        ss.max_lowered_m
    )
}

/// `world-builder smooth-terrain` (spec §4.8.8 Q7 (d)).
fn smooth_terrain(
    world: &std::path::Path,
    out: Option<PathBuf>,
    radius: f64,
    max_change: f64,
    key: Option<&ocw_world::manifest::SigningKeyPair>,
) {
    let t = Instant::now();
    let mut pkg = stage("read package", || read_package(world));
    let before = std::fs::metadata(world).map_or(0, |m| m.len());
    let (st, ss) = stage("smooth terrain", || {
        ocw_worldgen::terrain_smooth::smooth_package_terrain(&mut pkg, radius, max_change, true)
    });
    println!("{}", smooth_report(&st, &ss));
    let lines = stage("settle under the drawn roads", || {
        settle_under_drawn_roads(&mut pkg)
    });
    lines.iter().for_each(|l| println!("{l}"));
    let path = out.unwrap_or_else(|| world.to_path_buf());
    // The post-step's invariants (spec 4.8.10 W1).
    quality_cmd::after_post_step("smooth-terrain", &pkg);
    let bytes = stage("serialise", || pkg.to_bytes());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    stage("write", || {
        std::fs::write(&path, &bytes).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        })
    });
    println!(
        "{}: {:.1} MB -> {:.1} MB ({:+.3} MB), {:.1} s",
        path.display(),
        before as f64 / 1e6,
        bytes.len() as f64 / 1e6,
        (bytes.len() as f64 - before as f64) / 1e6,
        t.elapsed().as_secs_f64()
    );
    if path != world {
        dist::carry_manifest(world, &path);
    }
    stage("manifest + hash", || {
        dist::write_manifest(
            &path,
            &dist::ManifestArgs {
                id: None,
                name: None,
                version: None,
                dem_attribution: Vec::new(),
                patches: None,
            },
            key,
        )
    });
}

/// `world-builder road-layers` (spec 4.6 *Street lamps*, v9.10).
fn road_layers(world: &std::path::Path, out: &std::path::Path, pbf: &[PathBuf]) {
    let mut pkg = stage("read package", || read_package(world));
    let layers = stage("read OSM layers", || {
        ocw_worldgen::plan_check::read_layers_all(pbf).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    });
    let r = pkg
        .graph
        .as_deref()
        .map(|g| ocw_worldgen::plan_check::road_layers_for(g, &layers))
        .unwrap_or_default();
    println!(
        "road layers: {} edges with an OSM layer other than 0 ({} layered ways in the extracts)",
        r.edges.len(),
        layers.len()
    );
    pkg.look.road_layers = (!r.is_empty()).then_some(r);
    let bytes = stage("serialise", || pkg.to_bytes());
    if let Some(dir) = out.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(out, &bytes).unwrap_or_else(|e| {
        eprintln!("{}: {e}", out.display());
        std::process::exit(1);
    });
    if out != world {
        dist::carry_manifest(world, out);
    }
}

/// `world-builder tunnels` (spec 4.3, 4.8.1 `tunnel.*`).
fn tunnels(
    world: &std::path::Path,
    out: Option<PathBuf>,
    pbf: &[PathBuf],
    report_only: bool,
    key: Option<&ocw_world::manifest::SigningKeyPair>,
) {
    use ocw_worldgen::tunnels as tn;
    let t = Instant::now();
    let mut pkg = stage("read package", || read_package(world));
    let tags = if pbf.is_empty() {
        tn::TunnelTags::new()
    } else {
        let osm = ocw_worldgen::osm::OsmData::read_pbfs(pbf).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        });
        tn::tunnel_tags(&osm)
    };
    let before = tn::measure(&pkg, &tags);
    let buried = tn::buried_roads(&pkg);
    print!("{}", tn::format_report(&pkg, &before, &buried));
    if let Some(path) = out {
        // Laying the ground under a square at a tunnel's mouth can bare the
        // tube beside it: shaped again on that ground, its road is open
        // there or in a box. Nothing changes once no tube is bare.
        // (Where the package step noted its ground as settled, only what
        // the shaping changes.)
        let mut had = ground_marks::Marks::noted(world, &pkg);
        for round in 1..=TUNNEL_ROUNDS {
            let st = stage("shape terrain", || {
                let drawn = drawn_near_tunnels(&pkg);
                tn::shape_beside(&mut pkg, &tags, &drawn)
            });
            println!(
                "tunnels shaped: {} tunnels, {} vertices raised (up to {:.1} m), {} laid under open roads and galleries (moved up to {:.1} m), {} mound vertices kept (another road, or too high), {} left under a road more than {:.0} m above them, {:.0} m of bored stretches made open road (cutting or underpass), {:.0} m made cut-and-cover boxes",
                st.tunnels,
                st.raised,
                st.max_raise_m,
                st.laid,
                st.max_lay_m,
                st.kept_for_roads,
                st.left_floating,
                tn::FILL_MAX_M,
                st.cut_open_m,
                st.boxed_m
            );
            // A mound raised beside a road slopes over it between the
            // grid's vertices.
            let lines = stage("settle under the drawn roads", || {
                settle_changed(&mut pkg, &mut had)
            });
            lines.iter().for_each(|l| println!("{l}"));
            let bare = tn::check(&pkg, &tags).len();
            if bare == 0 {
                break;
            }
            println!("round {round}: {bare} tube(s) bare after the settling");
        }
        let after = tn::measure(&pkg, &tags);
        let report = tn::format_report(&pkg, &after, &[]);
        println!("after shaping: {}", report.lines().next().unwrap_or(""));
        // The post-step's invariants (spec 4.8.10 W1).
        quality_cmd::after_post_step("tunnels", &pkg);
        let bytes = stage("serialise", || pkg.to_bytes());
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::write(&path, &bytes).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        });
        had.note(&path);
        if path != world {
            dist::carry_manifest(world, &path);
        }
        dist::write_manifest(
            &path,
            &dist::ManifestArgs {
                id: None,
                name: None,
                version: None,
                dem_attribution: Vec::new(),
                patches: None,
            },
            key,
        );
        println!("{}: {:.1} MB", path.display(), bytes.len() as f64 / 1e6);
    }
    let exposed = tn::check(&pkg, &tags);
    let proj = pkg.projection();
    for (way, a, b, w, at) in &exposed {
        let (la, lo) = proj.unproject(*at);
        println!(
            "tunnel.exposed way {way}: {a:.0}-{b:.0} m, the tube {w:.1} m out of the terrain at {la:.5},{lo:.5}"
        );
    }
    println!(
        "tunnel check: {} exposed stretches ({:.0} m); {:.1} s",
        exposed.len(),
        exposed.iter().map(|e| e.2 - e.1 + 2.0).sum::<f64>(),
        t.elapsed().as_secs_f64()
    );
    if !exposed.is_empty() && !report_only {
        std::process::exit(2);
    }
}

fn shore_report(s: &ocw_worldgen::shore::ShoreStats) -> String {
    format!(
        "clean: shorelines fitted to {} outlines: {} band vertices ({} raised up to {:.2} m, {} lowered up to {:.2} m, {} kept under roads and buildings, {} without a level near, {} land vertices left dry below the water), {} new water levels",
        s.outlines,
        s.band,
        s.raised,
        s.max_raise_m,
        s.lowered,
        s.max_lower_m,
        s.kept,
        s.no_level,
        s.dry_kept,
        s.new_levels
    )
}

fn river_report(s: &ocw_worldgen::shore::RiverStats) -> String {
    format!(
        "clean: rivers and streams along their course (WATR): {} wide at their level, {} streams draped, {} pieces, {:.1} km ({} points inside lakes and the sea left out); {} vertices carved under the wide ones, {} raised beside them, {} grid water levels replaced",
        s.wide, s.draped, s.pieces, s.km, s.in_areas, s.carved, s.raised, s.levels_dropped
    )
}

/// The shore offsets (m) as "p50 / p90 / p99 / max over N points".
fn offsets_summary(v: &[f64]) -> String {
    if v.is_empty() {
        return "no shore points".into();
    }
    let q = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
    format!(
        "p50 {:.2} / p90 {:.2} / p99 {:.2} / max {:.2} m over {} points",
        q(0.5),
        q(0.9),
        q(0.99),
        v[v.len() - 1],
        v.len()
    )
}

/// `world-builder pylons` (see [`Cmd::Pylons`]).
fn pylons(
    world: &std::path::Path,
    pbf: &[PathBuf],
    out: Option<PathBuf>,
    key: Option<&ocw_world::manifest::SigningKeyPair>,
) {
    let mut pkg = stage("read package", || read_package(world));
    let data = read_barriers(pbf, &pkg);
    let proj = pkg.projection();
    let lines = data.power_lines.len();
    let dismantled = data.power_lines.iter().filter(|l| l.dismantled).count();
    let n = stage("dismantled towers", || {
        ocw_worldgen::obstacles::remove_dismantled_towers(&mut pkg, &data, &proj)
    });
    println!(
        "pylons: {lines} power lines ({dismantled} dismantled); {n} towers of dismantled lines removed from OBST"
    );
    let path = out.unwrap_or_else(|| world.to_path_buf());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&path, pkg.to_bytes()).unwrap_or_else(|e| {
        eprintln!("{}: {e}", path.display());
        std::process::exit(1);
    });
    if path != world {
        dist::carry_manifest(world, &path);
    }
    dist::write_manifest(
        &path,
        &dist::ManifestArgs {
            id: None,
            name: None,
            version: None,
            dem_attribution: Vec::new(),
            patches: None,
        },
        key,
    );
}

/// The sea's frame of a built package: its tiles and
/// [`SEA_FRAME_MARGIN_M`] around (spec 4.6).
fn sea_frame(pkg: &ocw_world::WorldPackage) -> [f64; 4] {
    let size = f64::from(pkg.tile_size_m);
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for k in pkg.tiles.keys() {
        let o = k.origin(size);
        lo = [lo[0].min(o[0]), lo[1].min(o[1])];
        hi = [hi[0].max(o[0] + size), hi[1].max(o[1] + size)];
    }
    let m = SEA_FRAME_MARGIN_M;
    [lo[0] - m, lo[1] - m, hi[0] + m, hi[1] + m]
}

/// The build check `water.on_land` (spec 4.8.1): water drawn where OSM
/// has land. Prints the worst cases on stderr; `true` if there are any.
fn water_on_land_failed(
    pkg: &ocw_world::WorldPackage,
    areas: &[ocw_worldgen::landuse::Area],
    sea: Option<&ocw_worldgen::landuse::Area>,
    lines: &[ocw_worldgen::landuse::WaterLine],
) -> bool {
    let t = stage("water on land", || {
        ocw_worldgen::lint::water_on_land(pkg, areas, sea, lines)
    });
    if t.count == 0 {
        println!("water on land: none");
        return false;
    }
    let mut r = ocw_worldgen::lint::LintReport::default();
    r.tallies.insert("water.on_land".into(), t);
    let text = ocw_worldgen::lint::format_report(&r, pkg.projection());
    // Skip the report's road line.
    eprint!(
        "error: water drawn where OSM has land (spec 4.8.1 water.on_land):\n{}",
        text.lines()
            .skip(1)
            .map(|l| format!("{l}\n"))
            .collect::<String>()
    );
    true
}

/// `world-builder shores` (see [`Cmd::Shores`]).
fn shores(
    world: &std::path::Path,
    pbf: &[PathBuf],
    out: Option<PathBuf>,
    key: Option<&ocw_world::manifest::SigningKeyPair>,
) {
    let t = Instant::now();
    let mut pkg = stage("read package", || read_package(world));
    let before = std::fs::metadata(world).map_or(0, |m| m.len());
    let mut data = ocw_worldgen::areas::AreaData::read_pbfs(pbf).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    if let Some(r) = &pkg.region {
        let [s, w, n, e] = r.bounds();
        let m = LOAD_MARGIN_DEG;
        data.retain_near((s - m, w - m, n + m, e + m));
    }
    let proj = pkg.projection();
    let (areas, lines) = stage("areas", || ocw_worldgen::landuse::extract(&data, &proj));
    let sea = stage("sea", || {
        ocw_worldgen::landuse::sea(&data, &proj, sea_frame(&pkg))
    });
    let outlines = ocw_worldgen::shore::outlines(&areas, sea.area.as_ref());
    let sp = pkg.spacing_m();
    let surfaces = match pkg.graph.as_ref() {
        Some(g) => {
            let js = match pkg.junctions.as_ref() {
                Some(j) => ocw_world::junction::JunctionSet::with_index(g, j.index_for(g)),
                None => ocw_world::junction::JunctionSet::new(g),
            };
            ocw_worldgen::junctions::surface_samples(g, &js, 0.5)
        }
        None => Vec::new(),
    };
    let kept = ocw_worldgen::shore::kept_vertices(&pkg, &surfaces);
    let graph = pkg.graph.clone();
    let spans = graph
        .as_ref()
        .map(|g| ocw_worldgen::junctions::bridge_spans(&pkg, g))
        .unwrap_or_default();
    let zone = graph
        .as_ref()
        .map(|g| ocw_worldgen::clean::RoadZone::new(g, &spans));
    let on_road = |p: [f64; 2]| zone.as_ref().is_some_and(|z| z.covers(p, sp));
    let was = stage("shore offsets before", || {
        ocw_worldgen::shore::shore_offsets_at(&pkg, &outlines, 5.0, 15.0, &on_road)
    });
    let st = stage("shorelines", || {
        ocw_worldgen::shore::fit_shores(&mut pkg, &outlines, &kept, &on_road)
    });
    println!("{}", shore_report(&st));
    let rs = stage("rivers", || {
        ocw_worldgen::shore::rivers(&mut pkg, &lines, &outlines, &kept, &on_road)
    });
    println!("{}", river_report(&rs));
    let now = stage("shore offsets after", || {
        ocw_worldgen::shore::shore_offsets_at(&pkg, &outlines, 5.0, 15.0, &on_road)
    });
    // Lakes and wide water (at least 3 grid steps across on average) and
    // the narrow areas (rivers drawn as areas), apart.
    let wide: Vec<bool> = outlines
        .iter()
        .map(|o| o.mean_width() >= 3.0 * sp)
        .collect();
    let part = |v: &[(f64, [f64; 2], usize)], w: bool| -> Vec<f64> {
        v.iter().filter(|o| wide[o.2] == w).map(|o| o.0).collect()
    };
    for (w, what) in [(true, "wide water"), (false, "narrow areas")] {
        println!(
            "shore offset from the outline, {what}, before: {}",
            offsets_summary(&part(&was, w))
        );
        println!(
            "shore offset from the outline, {what}, after:  {}",
            offsets_summary(&part(&now, w))
        );
    }
    if let Some(worst) = now.iter().rev().find(|o| wide[o.2]) {
        println!(
            "worst wide shore after: {:.1} m at {:.0},{:.0}",
            worst.0, worst.1[0], worst.1[1]
        );
    }
    let path = out.unwrap_or_else(|| world.to_path_buf());
    // The post-step's invariants (spec 4.8.10 W1).
    quality_cmd::after_post_step("shores", &pkg);
    let bytes = stage("serialise", || pkg.to_bytes());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    stage("write", || {
        std::fs::write(&path, &bytes).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        })
    });
    println!(
        "{}: {:.1} MB -> {:.1} MB ({:+.3} MB), {:.1} s",
        path.display(),
        before as f64 / 1e6,
        bytes.len() as f64 / 1e6,
        (bytes.len() as f64 - before as f64) / 1e6,
        t.elapsed().as_secs_f64()
    );
    if path != world {
        dist::carry_manifest(world, &path);
    }
    stage("manifest + hash", || {
        dist::write_manifest(
            &path,
            &dist::ManifestArgs {
                id: None,
                name: None,
                version: None,
                dem_attribution: Vec::new(),
                patches: None,
            },
            key,
        )
    });
}

/// Where to look at the obstacles (scenes, checks): rows of road bollards
/// (three or more within 8 m) and the longest bridges, in package metres.
fn print_obstacle_examples(pkg: &ocw_world::WorldPackage) {
    use ocw_world::obstacles::ObstacleKind;
    let Some(o) = &pkg.obstacles else {
        return;
    };
    let bollards: Vec<[f32; 2]> = o
        .tiles
        .values()
        .flat_map(|t| &t.points)
        .filter(|p| p.kind == ObstacleKind::Bollard && p.road_barrier())
        .map(|p| p.pos)
        .collect();
    let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let mut rows: Vec<([f32; 2], usize)> = Vec::new();
    for b in &bollards {
        let n = bollards.iter().filter(|c| near(*b, **c) < 8.0).count();
        if n >= 3 && rows.iter().all(|(r, _)| near(*r, *b) > 50.0) {
            rows.push((*b, n));
        }
    }
    rows.sort_by_key(|a| std::cmp::Reverse(a.1));
    for (p, n) in rows.iter().take(8) {
        println!("  road bollards: {n} at {:.0},{:.0}", p[0], p[1]);
    }
    // What the server and the clients build from it (spec §14 Phase 12 K3).
    let t = Instant::now();
    if let Some(w) = ocw_world::obstacles::WorldObstacles::from_package(pkg) {
        let load_s = t.elapsed().as_secs_f64();
        let keys: Vec<ocw_world::TileKey> = w.tiles().collect();
        let t = Instant::now();
        let (mut most, mut total) = (0, 0);
        for k in &keys {
            let n = w.tile_index(*k).map_or(0, |i| i.len());
            most = most.max(n);
            total += n;
        }
        println!(
            "  world obstacles: {:.1} MB in memory, {} tiles, built in {load_s:.2} s; tile index {:.2} ms per tile ({} solids on average, at most {most})",
            w.approx_bytes() as f64 / 1e6,
            keys.len(),
            t.elapsed().as_secs_f64() * 1000.0 / keys.len().max(1) as f64,
            total / keys.len().max(1)
        );
        println!(
            "  street lamp poles (riders hit them; mapped and along lit roads): {}",
            w.lamp_count()
        );
        // Roads through dense forest: the most trunks within 15 m of the
        // middle of an edge (a wild ride into the trees).
        if let Some(g) = &pkg.graph {
            let mut best: Vec<(usize, [f64; 2])> = Vec::new();
            let mut cache: std::collections::HashMap<ocw_world::TileKey, Option<_>> =
                std::collections::HashMap::new();
            let size = f64::from(pkg.tile_size_m);
            for e in g.edges.iter().filter(|e| !e.bridge && !e.tunnel) {
                let p = e.points[e.points.len() / 2];
                let key = ocw_world::TileKey::containing(p, size);
                let index = cache.entry(key).or_insert_with(|| w.tile_index(key));
                let Some(index) = index else { continue };
                let mut found = Vec::new();
                index.query(
                    [p[0] - 15.0, p[1] - 15.0],
                    [p[0] + 15.0, p[1] + 15.0],
                    &mut found,
                );
                let n = found
                    .iter()
                    .filter(|s| s.kind == ObstacleKind::Tree)
                    .count();
                best.push((n, p));
            }
            best.sort_by_key(|b| std::cmp::Reverse(b.0));
            for (n, p) in best.iter().take(5) {
                println!("  forest road: {n} trunks near {:.0},{:.0}", p[0], p[1]);
            }
        }
    }
    let mut bridges: Vec<&ocw_world::bridges::Bridge> = pkg
        .bridges
        .iter()
        .flat_map(|t| t.values())
        .flatten()
        .collect();
    bridges.sort_by(|a, b| b.length_m().total_cmp(&a.length_m()));
    for b in bridges.iter().take(5) {
        let (mid, _) = b.at(b.length_m() / 2.0);
        println!(
            "  bridge: {:.0} m {:?} {:?} at {:.0},{:.0} (deck {:.0} m)",
            b.length_m(),
            b.structure,
            b.railing,
            mid[0],
            mid[2],
            mid[1]
        );
    }
}

/// What [`obstacles`] renews.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ObstacleMode {
    /// `world-builder obstacles`: the whole section from OSM.
    All,
    /// `world-builder street-lamps`: only the mapped street lamps.
    Lamps,
    /// `world-builder barriers`: only the barriers cut at the kerb (no
    /// OSM read).
    Barriers,
}

/// `world-builder zone-seams` (spec 4.8.10 W2c (6), R4).
fn zone_seams(world: &std::path::Path, across: &std::path::Path, dry_run: bool, verbose: bool) {
    let mut a = stage("read package", || read_package(world));
    let mut b = stage("read package", || read_package(across));
    if verbose {
        for (pkg, other) in [(&a, &b), (&b, &a)] {
            let (g, go) = (
                pkg.graph.as_deref().unwrap(),
                other.graph.as_deref().unwrap(),
            );
            let links = ocw_world::border::match_border(
                ocw_world::border::Placed {
                    graph: g,
                    projection: pkg.projection(),
                },
                ocw_world::border::Placed {
                    graph: go,
                    projection: other.projection(),
                },
            );
            for l in links {
                let end = g.vertices[l.here.0 as usize];
                println!("  {} edge {} at {:?}:", pkg.name, l.here_edge, end);
                for (r, y, h, lat, lon) in
                    ocw_worldgen::zone_seam::strip_heights_near(pkg, l.here_edge, end, 12.0)
                {
                    println!("    {r:6.2} m: drawn {y:.3}, profile {h:.3} at {lat:.8},{lon:.8}");
                }
                for q in g.edges[l.here_edge]
                    .points
                    .iter()
                    .rev()
                    .take(3)
                    .chain(g.edges[l.here_edge].points.iter().take(3))
                {
                    let (lat, lon) = pkg.projection().unproject(*q);
                    println!("    edge point {lat:.8},{lon:.8}");
                }
            }
        }
    }
    let r = stage("zone seams", || {
        ocw_worldgen::zone_seam::seam_packages(&mut a, &mut b)
    });
    for l in &r.links {
        println!(
            "  way {} at {:.5},{:.5}: ends {:.3} m apart, step {:.3} m, {:.2}° apart, widths {:.2} / {:.2} m; {}",
            l.osm_way,
            l.lat,
            l.lon,
            l.gap_m,
            l.step_m,
            l.angle_deg,
            l.widths_m[0],
            l.widths_m[1],
            match &l.left {
                Some(w) => format!("left: {w}"),
                None => format!(
                    "seamed (ramps {:.0} / {:.0} m, end strips {} / {})",
                    l.ramps_m[0], l.ramps_m[1], l.ends[0], l.ends[1]
                ),
            }
        );
    }
    println!("{}", r.summary());
    if dry_run || r.seamed() == 0 {
        return;
    }
    // The barriers again, each against both zones' roads as drawn now
    // (W2c (5) / (6)).
    let ca = stage("barriers cut at the kerb (OBST)", || {
        ocw_render::barrier_cut::cut_package_across(&mut a, &[&b])
    });
    let cb = stage("barriers cut at the kerb (OBST)", || {
        ocw_render::barrier_cut::cut_package_across(&mut b, &[&a])
    });
    println!("{}\n{}", ca.summary(), cb.summary());
    println!("{}\n{}", open_barriers(&mut a), open_barriers(&mut b));
    write_package(&a, world);
    write_package(&b, across);
    println!("written: {} and {}", world.display(), across.display());
}

/// The barrier lines of `pkg` cut back at the kerb line (spec 4.8.10 W2c
/// (5), R10; `ocw_render::barrier_cut`), after its junctions are stored,
/// then opened at their gates ([`open_barriers`]).
fn cut_barriers(pkg: &mut ocw_world::WorldPackage) -> String {
    let cut = stage("barriers cut at the kerb (OBST)", || {
        ocw_render::barrier_cut::cut_package(pkg)
    });
    format!("{}\n{}", cut.summary(), open_barriers(pkg))
}

/// No fence in a fence (decision 2026-12-24, spec 14 Phase 12, 12B): the
/// gates of `pkg` set in their lines, one of two lines on each other left,
/// stored as every reader takes them (`ocw_world::obstacles::openings`).
fn open_barriers(pkg: &mut ocw_world::WorldPackage) -> String {
    let size = pkg.tile_size_m;
    pkg.obstacles.as_mut().map_or_else(String::new, |o| {
        stage("no fence in a fence (OBST)", || {
            ocw_world::obstacles::open_barriers(o, size)
        })
        .summary()
    })
}

/// `world-builder obstacles` (spec §14 Phase 12 K3), `street-lamps` (only
/// the mapped street lamps replaced) or `barriers` (only the barriers cut
/// at the kerb).
fn obstacles(
    world: &std::path::Path,
    pbf: &[PathBuf],
    out: Option<PathBuf>,
    key: Option<&ocw_world::manifest::SigningKeyPair>,
    mode: ObstacleMode,
) {
    let t = Instant::now();
    let mut pkg = stage("read package", || read_package(world));
    let before = std::fs::metadata(world).map_or(0, |m| m.len());
    let data = if mode == ObstacleMode::Barriers {
        ocw_worldgen::obstacles::BarrierData::default()
    } else {
        read_barriers(pbf, &pkg)
    };
    let proj = pkg.projection();
    if mode == ObstacleMode::Barriers {
        println!("{}", cut_barriers(&mut pkg));
    } else if mode == ObstacleMode::Lamps {
        let st = stage("street lamps (OBST)", || {
            ocw_worldgen::obstacles::set_street_lamps(&mut pkg, &data, &proj)
        });
        println!("street lamps (OBST): {}", st.summary());
        let (_, c) = stage("place lamps", || {
            ocw_world::lamps::package_lamps_counted(&pkg)
        });
        println!(
            "street lamps placed: {} mapped in OSM ({} moved out of a road, {} left out), {} along lit roads ({} skipped near a mapped one)",
            c.osm, c.osm_moved, c.osm_left_out, c.rows, c.rows_skipped
        );
        // Where to look at them: the tiles with the most mapped lamps.
        let mut tiles: Vec<(usize, [f32; 2])> = pkg
            .obstacles
            .iter()
            .flat_map(|o| o.tiles.values())
            .filter_map(|t| {
                let l: Vec<[f32; 2]> = t
                    .points
                    .iter()
                    .filter(|p| p.kind == ocw_world::obstacles::ObstacleKind::StreetLamp)
                    .map(|p| p.pos)
                    .collect();
                l.first().map(|p| (l.len(), *p))
            })
            .collect();
        tiles.sort_by_key(|t| std::cmp::Reverse(t.0));
        let all: Vec<String> = tiles
            .iter()
            .map(|(n, p)| format!("{n}@{:.0},{:.0}", p[0], p[1]))
            .collect();
        println!("mapped street lamps by tile: {}", all.join(" "));
        for (n, p) in tiles.iter().take(6) {
            println!(
                "  mapped street lamps: {n} in the tile of {:.0},{:.0}",
                p[0], p[1]
            );
        }
    } else {
        let st = stage("obstacles (OBST)", || {
            ocw_worldgen::obstacles::add_obstacles(&mut pkg, &data, &proj)
        });
        println!("obstacles (OBST): {}", st.summary());
        println!("{}", cut_barriers(&mut pkg));
    }
    print_obstacle_examples(&pkg);
    let path = out.unwrap_or_else(|| world.to_path_buf());
    // The post-step's invariants (spec 4.8.10 W1).
    quality_cmd::after_post_step("obstacles", &pkg);
    let bytes = stage("serialise", || pkg.to_bytes());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    stage("write", || {
        std::fs::write(&path, &bytes).unwrap_or_else(|e| {
            eprintln!("{}: {e}", path.display());
            std::process::exit(1);
        })
    });
    print_sections(&bytes);
    println!(
        "{}: {:.1} MB -> {:.1} MB ({:+.2} MB), {:.1} s",
        path.display(),
        before as f64 / 1e6,
        bytes.len() as f64 / 1e6,
        (bytes.len() as f64 - before as f64) / 1e6,
        t.elapsed().as_secs_f64()
    );
    if path != world {
        dist::carry_manifest(world, &path);
    }
    stage("manifest + hash", || {
        dist::write_manifest(
            &path,
            &dist::ManifestArgs {
                id: None,
                name: None,
                version: None,
                dem_attribution: Vec::new(),
                patches: None,
            },
            key,
        )
    });
}

/// The share of each land class, largest first.
fn landuse_summary(cells: &[usize]) -> String {
    let total: usize = cells.iter().sum::<usize>().max(1);
    let mut v: Vec<(usize, usize)> = cells
        .iter()
        .copied()
        .enumerate()
        .filter(|c| c.1 > 0)
        .collect();
    v.sort_by_key(|a| std::cmp::Reverse(a.1));
    v.iter()
        .map(|&(code, n)| {
            let class = ocw_world::landuse::LandClass::from_code(code as u8).expect("known code");
            format!("{class:?} {:.1} %", 100.0 * n as f64 / total as f64)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Prints the tagged sections of a package (tag and size).
fn print_sections(bytes: &[u8]) {
    let sections = ocw_world::package::section_sizes(bytes);
    if sections.is_empty() {
        println!("format OCWPKG01 (no sections)");
    } else {
        let list: Vec<String> = sections
            .iter()
            .map(|(tag, len)| {
                format!(
                    "{} {:.2} MB",
                    String::from_utf8_lossy(tag),
                    *len as f64 / 1e6
                )
            })
            .collect();
        println!("format OCWPKG02, sections: {}", list.join(", "));
    }
}

/// Distance from `p` to the segment `a`-`b`.
fn segment_distance(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dz * dz;
    let t = if len2 > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    ((p[0] - a[0] - t * dx).powi(2) + (p[1] - a[1] - t * dz).powi(2)).sqrt()
}

/// `world-builder areas`: which OSM areas and waterways shape a point.
fn areas_at(pbf: &std::path::Path, (lat, lon): (f64, f64), radius: f64) {
    let (mut data, controls) =
        ocw_worldgen::areas::AreaData::read_water_pbf(pbf).unwrap_or_else(|e| {
            eprintln!("{}: {e}", pbf.display());
            std::process::exit(1);
        });
    let proj = ocw_world::geo::Projection::local(lat, lon);
    // Keep complete ways and multipolygons that meet the search box.
    // Projecting the water graph of an entire extract for a local query
    // would otherwise dominate the diagnostic.
    let margin = radius.max(1.) + 1.;
    let (s, w) = proj.unproject([-margin, margin]);
    let (n, e) = proj.unproject([margin, -margin]);
    data.retain_near((s, w, n, e));
    let local = |ring: &Vec<(f64, f64)>| -> Vec<[f64; 2]> {
        ring.iter().map(|&(a, b)| proj.project(a, b)).collect()
    };
    let tags = |t: &ocw_worldgen::osm::Tags| {
        let mut v: Vec<String> = t.iter().map(|(k, v)| format!("{k}={v}")).collect();
        v.sort();
        v.join(" ")
    };
    for a in data.areas() {
        let rings: Vec<Vec<[f64; 2]>> = a.outer.iter().chain(&a.inner).map(local).collect();
        if ocw_worldgen::areas::inside_rings([0.0, 0.0], &rings) {
            let points: usize = rings.iter().map(Vec::len).sum();
            println!(
                "{} {} ({} rings, {points} points): {:?}  {}",
                if a.id < 0 { "relation" } else { "way" },
                a.id.abs(),
                rings.len(),
                ocw_worldgen::landuse::classify(a.tags),
                tags(a.tags)
            );
        }
    }
    let network = ocw_worldgen::water::network::Network::from_areas(&data, &controls, &proj);
    let mut printed = std::collections::HashSet::new();
    for (w, pts) in data.waterways() {
        let p: Vec<[f64; 2]> = local(&pts);
        let d = p
            .windows(2)
            .map(|s| segment_distance([0.0, 0.0], s[0], s[1]))
            .fold(f64::INFINITY, f64::min);
        if d <= radius {
            println!("waterway way {} {d:.1} m away, {}", w.id, tags(&w.tags));
            if let Some(line) = network.channels.get(&w.id) {
                println!(
                    "  width {} m ({}){}",
                    line.width_m,
                    if line.measured_width {
                        "mapped"
                    } else {
                        "estimated"
                    },
                    if line.covered { ", covered" } else { "" }
                );
                for id in &line.nodes {
                    let node = &network.nodes[id];
                    if node.anchored()
                        && node.point[0].hypot(node.point[1]) <= radius
                        && printed.insert(id)
                    {
                        println!(
                            "  node {id} {:?} → {:?}{}{}",
                            node.incoming,
                            node.outgoing,
                            node.control
                                .map(|control| format!(" {control:?}"))
                                .unwrap_or_default(),
                            if node.ambiguous() {
                                " (check flow direction)"
                            } else {
                                ""
                            }
                        );
                    }
                }
            }
        }
    }
}

/// `world-builder dem-import`: XYZ / GeoTIFF tiles → averaged GeoTIFFs.
fn dem_import(
    crs: ocw_worldgen::crs::Crs,
    cell: f64,
    tile_m: f64,
    out: &std::path::Path,
    files: &[PathBuf],
) {
    let t = Instant::now();
    if let Err(e) = std::fs::create_dir_all(out) {
        eprintln!("{}: {e}", out.display());
        std::process::exit(1);
    }
    let import = |f: &PathBuf| -> Result<String, String> {
        let stem = f.file_stem().and_then(|s| s.to_str()).unwrap_or("tile");
        let target = out.join(format!("{stem}.tif"));
        if target.exists() {
            return Ok(format!("{}: have it", target.display()));
        }
        let err = |e: ocw_worldgen::dem::DemError| format!("{}: {e}", f.display());
        let ext = f
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let tile = match ext.as_str() {
            "tif" | "tiff" => GridTile::read_geotiff(f, Some(crs)).map_err(err)?,
            _ => GridTile::read_xyz(f, crs).map_err(err)?,
        };
        let factor = (cell / tile.cell).round();
        if factor < 1.0 || (factor * tile.cell - cell).abs() > 1e-6 {
            return Err(format!(
                "{}: --cell {cell} is not a multiple of its {} m",
                f.display(),
                tile.cell
            ));
        }
        // Grids with their cell centres on the lattice (IGN MDT05) are
        // moved onto it first, so their tiles join a layer.
        let r = tile
            .on_lattice()
            .padded_to(tile_m)
            .resampled(factor as usize)
            .map_err(err)?;
        r.write_geotiff(&target).map_err(err)?;
        let (lo, hi) = r
            .data
            .iter()
            .filter(|v| !v.is_nan())
            .fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
        Ok(format!(
            "{}: {} x {} at {} m, {:.1} % data, {lo:.1}-{hi:.1} m",
            target.display(),
            r.nx,
            r.ny,
            r.cell,
            100.0 * r.valid_fraction()
        ))
    };
    let threads = std::thread::available_parallelism()
        .map_or(4, std::num::NonZero::get)
        .min(8);
    let per = files.len().div_ceil(threads).max(1);
    let lines: Vec<Result<String, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = files
            .chunks(per)
            .map(|c| scope.spawn(move || c.iter().map(import).collect::<Vec<_>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("import thread"))
            .collect()
    });
    let mut failed = 0;
    for l in lines {
        match l {
            Ok(l) => println!("{l}"),
            Err(e) => {
                failed += 1;
                eprintln!("{e}");
            }
        }
    }
    println!(
        "dem-import: {} files, {failed} failed, {:.1} s",
        files.len(),
        t.elapsed().as_secs_f64()
    );
    if failed > 0 {
        std::process::exit(1);
    }
}

/// Lower-left corners (km) of the `size` m tiles on the lattice shifted
/// by `phase` that overlap the lat/lon box.
fn dem_tiles(
    crs: ocw_worldgen::crs::Crs,
    bbox: &Region,
    size: f64,
    phase: (f64, f64),
) -> Vec<(i64, i64)> {
    let b = crs.bounds_of(bbox.min_lat, bbox.min_lon, bbox.max_lat, bbox.max_lon);
    let first = |lo: f64, ph: f64| ((lo - ph) / size).floor() as i64;
    let last = |hi: f64, ph: f64| ((hi - ph) / size).ceil() as i64 - 1;
    let mut out = Vec::new();
    for i in first(b[0], phase.0)..=last(b[2], phase.0) {
        for j in first(b[1], phase.1)..=last(b[3], phase.1) {
            let e = phase.0 + i as f64 * size;
            let n = phase.1 + j as f64 * size;
            out.push(((e / 1000.0).round() as i64, (n / 1000.0).round() as i64));
        }
    }
    out
}

/// The box round a road graph, for the elevation tiles.
fn graph_box(g: &ocw_world::graph::RoadGraph, proj: &ocw_world::geo::Projection) -> Region {
    let mut near = Region {
        min_lat: f64::INFINITY,
        min_lon: f64::INFINITY,
        max_lat: f64::NEG_INFINITY,
        max_lon: f64::NEG_INFINITY,
        polygon: Polygon::default(),
        origin: None,
        kind: Default::default(),
    };
    for &v in &g.vertices {
        let (la, lo) = proj.unproject(v);
        near.min_lat = near.min_lat.min(la);
        near.max_lat = near.max_lat.max(la);
        near.min_lon = near.min_lon.min(lo);
        near.max_lon = near.max_lon.max(lo);
    }
    near
}

fn steep_roads(src: &SourceArgs, world: &std::path::Path, out: &std::path::Path, no_dem: bool) {
    let fail = |e: String| -> ! {
        eprintln!("{e}");
        std::process::exit(1)
    };
    if let Ok(input) = world.canonicalize()
        && out.canonicalize().is_ok_and(|output| output == input)
    {
        fail("choose an output file different from the world".into());
    }
    let pkg = if world.extension().is_some_and(|x| x == "ocwroads") {
        roads_cmd::read(world).unwrap_or_else(|e| fail(e)).pkg
    } else {
        read_package(world)
    };
    let proj = pkg.projection();
    let Some(g) = &pkg.graph else {
        fail(format!("{}: no road graph", world.display()))
    };
    let dem = (!no_dem).then(|| load_dem(src, &graph_box(g, &proj)));
    if let Some(d) = &dem
        && d.tiles.is_empty()
        && d.grids.is_empty()
    {
        fail("no source elevation data loaded. Use --no-dem for a report without terrain".into());
    }
    let ground = |p: [f64; 2]| {
        let (lat, lon) = proj.unproject(p);
        dem.as_ref()?.elevation(lat, lon)
    };
    if let Err(e) = steep_cmd::run(&pkg, (!no_dem).then_some(&ground), out) {
        fail(format!("{}: {e}", out.display()));
    }
    println!("steep-roads: {}", out.display());
}

/// `profile-causes`: [`profile_causes_cmd::run`] on a roads file.
fn profile_causes(
    src: &SourceArgs,
    roads: &std::path::Path,
    out: &std::path::Path,
    around: Option<((f64, f64), f64)>,
) {
    let fail = |e: String| -> ! {
        eprintln!("{e}");
        std::process::exit(1)
    };
    let r = roads_cmd::read(roads).unwrap_or_else(|e| fail(e));
    let proj = r.pkg.projection();
    let Some(g) = &r.pkg.graph else {
        fail(format!("{}: no road graph", roads.display()))
    };
    let near = graph_box(g, &proj);
    let around = around.map(|((la, lo), m)| (proj.project(la, lo), m));
    let dem = load_dem(src, &near);
    if let Err(e) = profile_causes_cmd::run(g, &proj, &dem, out, around) {
        fail(format!("{}: {e}", out.display()));
    }
    println!("profile-causes: {}", out.display());
}

/// `world-builder dem-diff`: DTM minus SRTM where the DTM covers.
fn dem_diff(src: &SourceArgs, bbox: &Region, step: f64) {
    let dem = load_dem(src, bbox);
    let srtm = Dem::from_hgt(dem.tiles.clone());
    let proj = bbox.projection();
    let a = proj.project(bbox.max_lat, bbox.min_lon);
    let b = proj.project(bbox.min_lat, bbox.max_lon);
    let mut d: Vec<f64> = Vec::new();
    let (mut total, mut covered) = (0usize, 0usize);
    let mut z = a[1];
    while z <= b[1] {
        let mut x = a[0];
        while x <= b[0] {
            let (lat, lon) = proj.unproject([x, z]);
            total += 1;
            if dem.source_at(lat, lon) < dem.grids.len()
                && let (Some(h), Some(s)) = (dem.elevation(lat, lon), srtm.elevation(lat, lon))
            {
                covered += 1;
                d.push(h - s);
            }
            x += step;
        }
        z += step;
    }
    if d.is_empty() {
        println!("dem-diff: the DTM covers none of the {total} points");
        return;
    }
    d.sort_by(f64::total_cmp);
    let n = d.len() as f64;
    let mean = d.iter().sum::<f64>() / n;
    let rms = (d.iter().map(|v| v * v).sum::<f64>() / n).sqrt();
    let q = |p: f64| d[((n - 1.0) * p).round() as usize];
    println!(
        "dem-diff: {covered} of {total} points ({:.1} %) in the DTM; DTM - SRTM: mean {mean:+.2} m, RMS {rms:.2} m, p5 {:+.1} p50 {:+.1} p95 {:+.1} m, min {:+.1} max {:+.1} m",
        100.0 * covered as f64 / total.max(1) as f64,
        q(0.05),
        q(0.5),
        q(0.95),
        d[0],
        d[d.len() - 1]
    );
}

/// The water bodies of the extracts a package was built from (the lint's
/// river and lake checks) and the water drawn where they have land
/// (`water.on_land`, I10); `None` without extracts.
fn read_water(
    pkg: &ocw_world::WorldPackage,
    pbf: &[PathBuf],
) -> Option<(ocw_worldgen::water::WaterBodies, ocw_worldgen::lint::Tally)> {
    (!pbf.is_empty()).then(|| {
        let mut data = ocw_worldgen::areas::AreaData::read_pbfs(pbf).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        });
        if let Some(r) = &pkg.region {
            let [s, w, n, e] = r.bounds();
            let m = LOAD_MARGIN_DEG;
            data.retain_near((s - m, w - m, n + m, e + m));
        }
        let proj = pkg.projection();
        // Water drawn where OSM has land (spec 4.8.1 `water.on_land`).
        let (areas, lines) = ocw_worldgen::landuse::extract(&data, &proj);
        let sea = ocw_worldgen::landuse::sea(&data, &proj, sea_frame(pkg));
        let on_land = ocw_worldgen::lint::water_on_land(pkg, &areas, sea.area.as_ref(), &lines);
        (ocw_worldgen::water::extract_water(&data, &proj), on_land)
    })
}

/// `world-builder lint`: the world lint report of a package (spec 4.8.1).
fn lint(world: &std::path::Path, pbf: &[PathBuf], set: &[PathBuf]) {
    let t = Instant::now();
    let pkg = read_package(world);
    // The set it joins: one kind of projection (spec 4.7.3 KP).
    let mut members = vec![(world.display().to_string(), pkg.projection())];
    for p in set {
        let s = ocw_world::summary::summarize_file(p).unwrap_or_else(|e| {
            eprintln!("{}: {e}", p.display());
            std::process::exit(1);
        });
        members.push((p.display().to_string(), s.projection()));
    }
    match ocw_worldgen::lint::set_projections(&members) {
        Ok(line) => println!("{line}"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
    let water = read_water(&pkg, pbf);
    let mut report = ocw_worldgen::lint::lint(&pkg, water.as_ref().map(|w| &w.0));
    if let Some((_, t)) = water
        && t.count > 0
    {
        report.tallies.insert("water.on_land".into(), t);
    }
    print!(
        "{}",
        ocw_worldgen::lint::format_report(&report, pkg.projection())
    );
    // Roads without speed data (spec 14 Phase 18, 18E T2).
    match (&pkg.traffic, &pkg.graph) {
        (Some(t), Some(g)) => print!("{}", speed_report(&t.speed_coverage(g))),
        _ => println!(
            "traffic.speed: no TRFC section (an older package): every road gets the implied limit of its class"
        ),
    }
    println!("lint: {:.1} s", t.elapsed().as_secs_f64());
}

fn main() {
    // The build scripts' log of command lines (the build recipe, 16H Q17).
    recipe_cmd::log_invocation();
    let cli = Cli::parse();
    quality_cmd::set_mode(cli.invariants);
    let _ = HEIGHTS.set(cli.heights);
    SOLVE_THREADS.store(cli.solve_threads, std::sync::atomic::Ordering::Relaxed);
    let _ = SOLVE_ORDER.set(cli.solve_order);
    SOLVE_MEM.store(
        (cli.solve_mem_gb.max(0.0) * f64::from(1u32 << 30)) as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    match cli.command {
        Cmd::Areas { pbf, at, radius } => areas_at(&pbf, at, radius),
        Cmd::AreasIndex {
            worlds,
            osm,
            levels,
            version,
            margin_km,
            min_built_km2,
            key,
            out,
            list_incomplete,
        } => areas_index_cmd::run(areas_index_cmd::Args {
            worlds,
            osm,
            levels,
            version,
            margin_km,
            min_built_km2,
            key,
            out,
            list_incomplete,
        }),
        Cmd::Lint { world, pbf, set } => lint(&world, &pbf, &set),
        Cmd::Quality {
            world,
            out,
            pbf,
            quality_min,
            published,
            golden,
            name,
            plants,
            objects,
            no_holes,
            no_road_rules,
            across,
        } => quality_cmd::run(quality_cmd::QualityArgs {
            world,
            out,
            pbf,
            quality_min,
            published,
            golden,
            name,
            plants,
            objects,
            no_holes,
            no_road_rules,
            across,
        }),
        Cmd::RoadRules {
            world,
            tiles,
            across,
            csv,
            top,
            gate,
        } => road_rules_cmd::run(&world, tiles.as_deref(), &across, csv.as_ref(), top, &gate),
        Cmd::ZoneSeams {
            world,
            across,
            dry_run,
            verbose,
        } => zone_seams(&world, &across, dry_run, verbose),
        Cmd::Holes {
            world,
            tiles,
            csv,
            top,
            opened,
        } => holes_cmd::run(&world, tiles.as_deref(), csv.as_ref(), top, opened),
        Cmd::BuildingsOnRoads {
            world,
            pbf,
            name,
            out,
            top,
        } => buildings_on_roads_cmd::run(&world, &pbf, &name, &out, top),
        Cmd::BuildingsCheck {
            world,
            legacy,
            near,
            radius,
            top,
        } => buildings_cmd::run(&world, legacy, near.as_deref().map(|n| (n, radius)), top),
        Cmd::GradientCheck(args) => gradient_cmd::run(&args),
        Cmd::LightPlaces(args) => light_cmd::run(&args),
        Cmd::JunctionSteps {
            world,
            before,
            pbf,
            list,
        } => junction_steps_cmd::run(&world, before.as_ref(), &pbf, list),
        Cmd::RoadPlaces {
            world,
            csv,
            top,
            max_minutes,
            at,
            json,
            out,
        } => places_cmd::run(
            &world,
            csv.as_ref(),
            top,
            max_minutes,
            at.as_deref(),
            json.as_ref(),
            out.as_ref(),
        ),
        Cmd::DemImport {
            crs,
            cell,
            tile,
            out,
            files,
        } => dem_import(crs, cell, tile, &out, &files),
        Cmd::DemTiles {
            crs,
            bbox,
            size,
            phase,
        } => {
            for (e, n) in dem_tiles(crs, &bbox, size, phase) {
                println!("{e}_{n}");
            }
        }
        Cmd::DemDiff { src, bbox, step } => dem_diff(&src, &bbox, step),
        Cmd::ProfileCauses {
            src,
            roads,
            out,
            around,
            radius,
        } => profile_causes(&src, &roads, &out, around.map(|p| (p, radius))),
        Cmd::SteepRoads {
            world,
            out,
            dem,
            hgt,
            dem_cell,
            no_dem,
        } => {
            // A solved road graph already carries the roads and region.
            // Never compare another region with the pilot's default HGT.
            let src = SourceArgs {
                pbf: vec![],
                poly: vec![],
                hgt,
                dem,
                dem_cell,
            };
            steep_roads(&src, &world, &out, no_dem);
        }
        Cmd::ImageryCells {
            world,
            crs,
            cell,
            margin,
        } => {
            let pkg = read_package(&world);
            let proj = pkg.projection();
            let cells = ocw_worldgen::imagery::package_cells(
                pkg.tiles.keys().copied(),
                &proj,
                crs,
                f64::from(pkg.tile_size_m),
                cell,
                margin,
            );
            for (i, j) in cells {
                let km = |v: i64| v as f64 * cell / 1000.0;
                println!("{}_{}", km(i), km(j));
            }
        }
        Cmd::Calibrate {
            world,
            imagery,
            pbf,
            season_cells,
            corridor,
            corridor_pixel,
            corridor_quality,
            forest,
            forest_cells,
            out,
            sign_key,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            let corridor = ocw_worldgen::corridor::CorridorOptions {
                half_width_m: corridor,
                pixel_m: corridor_pixel,
                quality: corridor_quality,
                threads: 0,
            };
            calibrate(
                &world,
                &imagery,
                &pbf,
                (season_cells, corridor),
                forest.as_deref().map(|f| (f, forest_cells)),
                out,
                key.as_ref(),
            );
            print_stage_profile(None);
        }
        Cmd::Forest {
            world,
            forest: dir,
            cells,
            out,
            sign_key,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            forest(&world, &dir, cells, out, key.as_ref());
            print_stage_profile(None);
        }
        Cmd::Condition {
            world,
            pbf,
            out,
            sign_key,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            condition(&world, &pbf, out, key.as_ref());
            print_stage_profile(None);
        }
        Cmd::Vegetation {
            world,
            pbf,
            crops,
            out,
            sign_key,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            vegetation(&world, &pbf, crops.as_deref(), out, key.as_ref());
            print_stage_profile(None);
        }
        Cmd::Traffic {
            world,
            pbf,
            out,
            sign_key,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            traffic(&world, &pbf, out, key.as_ref());
            print_stage_profile(None);
        }
        Cmd::TrafficCounts {
            world,
            pbf,
            counts,
            out,
            tolerance,
            svg,
            report,
            sign_key,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            traffic_counts_cmd::run(&traffic_counts_cmd::Args {
                world: &world,
                pbf: &pbf,
                counts: &counts,
                out,
                key: key.as_ref(),
                tolerance_m: tolerance,
                svg,
                report,
            });
        }
        Cmd::Places {
            world,
            pbf,
            out,
            sign_key,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            places(&world, &pbf, out, key.as_ref());
            print_stage_profile(None);
        }
        Cmd::Junctions {
            world,
            out,
            pbf,
            sign_key,
            plan_only,
            report_only,
            legacy,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            if plan_only {
                junction_plan(&world, out, key.as_ref(), report_only);
            } else {
                junctions(&world, out, &pbf, key.as_ref(), legacy);
            }
            print_stage_profile(None);
        }
        Cmd::Tunnels {
            world,
            out,
            in_place,
            pbf,
            report_only,
            sign_key,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            let out = if in_place { Some(world.clone()) } else { out };
            tunnels(&world, out, &pbf, report_only, key.as_ref());
        }
        Cmd::RoadLayers { world, out, pbf } => road_layers(&world, &out, &pbf),
        Cmd::SmoothTerrain {
            world,
            out,
            radius,
            max_change,
            sign_key,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            smooth_terrain(&world, out, radius, max_change, key.as_ref());
            print_stage_profile(None);
        }
        Cmd::Obstacles {
            world,
            pbf,
            out,
            sign_key,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            obstacles(&world, &pbf, out, key.as_ref(), ObstacleMode::All);
            print_stage_profile(None);
        }
        Cmd::Pylons {
            world,
            pbf,
            out,
            sign_key,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            pylons(&world, &pbf, out, key.as_ref());
            print_stage_profile(None);
        }
        Cmd::Shores {
            world,
            pbf,
            out,
            sign_key,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            shores(&world, &pbf, out, key.as_ref());
            print_stage_profile(None);
        }
        Cmd::Barriers {
            world,
            out,
            sign_key,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            obstacles(&world, &[], out, key.as_ref(), ObstacleMode::Barriers);
            print_stage_profile(None);
        }
        Cmd::StreetLamps {
            world,
            pbf,
            out,
            sign_key,
        } => {
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            obstacles(&world, &pbf, out, key.as_ref(), ObstacleMode::Lamps);
            print_stage_profile(None);
        }
        Cmd::Check { world, .. } if world.extension().is_some_and(|x| x == "ocwroads") => {
            // A region's solved roads: only their profiles' check.
            let r = roads_cmd::read(&world).unwrap_or_else(|e| {
                eprintln!("{e}");
                std::process::exit(1);
            });
            if let Some(g) = &r.pkg.graph {
                print_profile_check(g, &r.pkg.projection());
            }
        }
        Cmd::Check { world, peak } => {
            let bytes = std::fs::read(&world).unwrap_or_else(|e| {
                eprintln!("{}: {e}", world.display());
                std::process::exit(1);
            });
            let pkg = ocw_world::WorldPackage::from_bytes(&bytes).unwrap_or_else(|e| {
                eprintln!("{}: {e}", world.display());
                std::process::exit(1);
            });
            print_sections(&bytes);
            println!("tiles: {} ({} m grid)", pkg.tiles.len(), pkg.spacing_m());
            if let Some(g) = &pkg.graph {
                print_profile_check(g, &pkg.projection());
            }
            if let Some(l) = &pkg.landuse {
                println!(
                    "land use: {} tiles at {} cells/side: {}; {} water-level vertices",
                    l.tiles.len(),
                    l.cells,
                    landuse_summary(&l.histogram()),
                    l.tiles.values().map(|t| t.water.len()).sum::<usize>()
                );
            } else {
                println!("land use: none (the client shows plain grass and placeholder trees)");
            }
            if let Some(b) = &pkg.buildings {
                let all: Vec<&ocw_world::buildings::Building> = b.values().flatten().collect();
                let gabled = all
                    .iter()
                    .filter(|b| matches!(b.roof, ocw_world::buildings::Roof::Gabled { .. }))
                    .count();
                let tallest = all
                    .iter()
                    .map(|b| b.eave_y - b.base_y)
                    .fold(0.0f32, f32::max);
                println!(
                    "buildings: {} in {} tiles, {gabled} with gable roofs, tallest wall {tallest:.1} m",
                    all.len(),
                    b.len()
                );
                // Windows and doors under the drawn ground (4.8.11 (d)):
                // a buried window or door fails the check, a plain base
                // over a storey too.
                buildings_cmd::enforce(&buildings_cmd::measure(
                    &pkg,
                    ocw_render::house_check::HouseDrawing::PerSide,
                ));
            } else {
                println!("buildings: none");
            }
            let proj = pkg.projection();
            let mut missing = 0;
            for &(lat, lon, want) in &peak {
                let p = proj.project(lat, lon);
                match ocw_worldgen::package::highest_near(&pkg, p, 150.0) {
                    Some((h, q)) if (h - want).abs() <= 50.0 => println!(
                        "peak {lat},{lon} ({want:.0} m): terrain {h:.0} m at x {:.0} z {:.0}",
                        q[0], q[1]
                    ),
                    found => {
                        missing += 1;
                        println!(
                            "peak {lat},{lon} ({want:.0} m) MISSING at x {:.0} z {:.0}: {}",
                            p[0],
                            p[1],
                            found.map_or("no tile".into(), |(h, _)| format!("terrain {h:.0} m"))
                        );
                    }
                }
            }
            if let Some(p) = &pkg.look.palette {
                let sources: Vec<&str> = p.sources.iter().map(|s| s.name.as_str()).collect();
                println!(
                    "look: palette of {} colours from {}; {} roof colours; {}",
                    p.entries.len(),
                    sources.join(", "),
                    pkg.look
                        .roofs
                        .as_ref()
                        .map_or(0, |r| r.values().flatten().flatten().count()),
                    pkg.look
                        .seasons
                        .as_ref()
                        .map_or("no seasonal tints".to_string(), |s| {
                            let names: Vec<&str> =
                                s.seasons.iter().map(|i| i.season.name()).collect();
                            format!(
                                "seasonal tints ({}) in {} tiles",
                                names.join(", "),
                                s.tiles.len()
                            )
                        })
                );
            } else {
                println!("look: none (not calibrated)");
            }
            match &pkg.look.forest {
                Some(f) => {
                    let (n, mean, broad) = f.stats();
                    println!(
                        "forest cover: {} tiles × {}² cells, {n} with data, mean tree cover {:.0} %, broadleaved {}",
                        f.tiles.len(),
                        f.cells,
                        100.0 * mean,
                        broad.map_or("-".to_string(), |b| format!("{:.0} %", 100.0 * b))
                    );
                }
                None => println!("forest cover: none (fallback leaf mix)"),
            }
            if let Some(c) = &pkg.look.ortho {
                println!(
                    "orthophoto corridor: ±{} m at {} m/px in {} tiles, {} chunks, {:.1} MB",
                    c.half_width_m,
                    c.pixel_m,
                    c.tiles.len(),
                    c.chunk_count(),
                    c.image_bytes() as f64 / 1e6
                );
            }
            println!("{}", ocw_worldgen::lint::float_share(&pkg).line());
            let (worst, at, above, total) = pkg.road_pokes(1.0);
            println!(
                "terrain above road surface: {above} of {total} samples ({:.3} %), worst {:.2} m at x {:.0} z {:.0}",
                100.0 * above as f64 / total.max(1) as f64,
                worst,
                at[0],
                at[1]
            );
            // Diagnostics: the terrain cell and the road points around the worst spot.
            let size = f64::from(pkg.tile_size_m);
            let key = ocw_world::package::TileKey::containing(at, size);
            if let Some(tile) = pkg.tiles.get(&key) {
                let o = key.origin(size);
                let (n, sp) = (pkg.samples as usize, pkg.spacing_m());
                let (i, k) = (
                    ((at[0] - o[0]) / sp) as usize,
                    ((at[1] - o[1]) / sp) as usize,
                );
                for (di, dk) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    println!(
                        "  vertex ({:.0},{:.0}) {:.1} m",
                        o[0] + (i + di) as f64 * sp,
                        o[1] + (k + dk) as f64 * sp,
                        tile.heights[(k + dk) * n + i + di]
                    );
                }
                for r in &tile.roads {
                    for p in &r.points {
                        let d = ((f64::from(p[0]) - at[0]).powi(2)
                            + (f64::from(p[2]) - at[1]).powi(2))
                        .sqrt();
                        if d < 15.0 {
                            println!(
                                "  road {:?} point ({:.1},{:.1}) {:.1} m, {:.1} m away",
                                r.class, p[0], p[2], p[1], d
                            );
                        }
                    }
                }
            }
            if missing > 0 {
                std::process::exit(1);
            }
            plants_cmd::enforce(&world);
            walls_cmd::enforce(&world);
            roofs_cmd::report(&world);
        }
        Cmd::Lod {
            world,
            dem,
            cover,
            around,
            zone,
            l1_km,
            l2_km,
            l3_km,
            version,
            out,
            threads,
            update,
            dirty_from,
        } => {
            let update = match (update, dirty_from) {
                (Some(u), Some(d)) => match lod_cmd::dirty_l1_of_report(&d) {
                    Ok(set) => Some((u, set)),
                    Err(e) => {
                        eprintln!("error: {e}");
                        std::process::exit(1);
                    }
                },
                _ => None,
            };
            let a = lod_cmd::LodArgs {
                worlds: world,
                dem,
                cover,
                around,
                zone,
                l1_km,
                l2_km,
                l3_km,
                version,
                out,
                threads,
                update,
            };
            if let Err(e) = lod_cmd::run(&a) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Cmd::OsmChanges { old, new, osc, out } => {
            if let Err(e) = incremental_cmd::osm_changes(&old, &new, &osc, &out) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Cmd::GridUpdate {
            prev,
            prev_world,
            world,
            changes,
            all,
            area,
            all_blocks,
            out,
            version,
            verify,
            strict,
            report,
            svg,
        } => {
            let a = incremental_cmd::UpdateArgs {
                prev,
                prev_world,
                world,
                changes,
                all,
                areas: area
                    .iter()
                    .map(|r| (r.min_lat, r.min_lon, r.max_lat, r.max_lon))
                    .collect(),
                all_blocks,
                out,
                version,
                verify,
                strict,
                report,
                svg,
            };
            if let Err(e) = incremental_cmd::update(&a) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Cmd::GridCompare {
            a,
            b,
            json,
            expect_same,
        } => {
            if let Err(e) = incremental_cmd::compare(&a, &b, json.as_deref(), expect_same) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Cmd::GridFirstRide {
            dir,
            at,
            radius,
            block_reach,
            zone,
            json,
        } => {
            if let Err(e) = incremental_cmd::first_ride(
                &dir,
                at.as_deref(),
                radius,
                block_reach,
                zone.as_deref(),
                json.as_deref(),
            ) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Cmd::GridRoutes { dir, key, out } => {
            let key = ocw_worldstore::keys::read_signing_key(&key).unwrap_or_else(|e| {
                eprintln!("error: {e}");
                std::process::exit(1);
            });
            if let Err(e) = grid_cmd::add_routes(&dir, &key, out.as_deref()) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Cmd::GridNames { dir, key, out } => {
            let key = key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                })
            });
            if let Err(e) = grid_cmd::add_names(&dir, key.as_ref(), out.as_deref()) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Cmd::Earth { command } => {
            let r = match command {
                EarthCmd::Merge {
                    earth,
                    region,
                    name,
                    key,
                    contracts,
                    osm,
                    dem,
                    keep_manifests,
                    no_objects,
                    wait,
                    stale_after,
                    anywhere,
                } => key
                    .map(|k| ocw_worldstore::keys::read_signing_key(&k))
                    .transpose()
                    .and_then(|key| {
                        earth_cmd::merge(&earth_cmd::MergeOpts {
                            earth: &earth,
                            region: &region,
                            name: &name,
                            key: key.as_ref(),
                            contracts: contracts.as_deref(),
                            osm,
                            dem,
                            keep_manifests,
                            objects: !no_objects,
                            wait: std::time::Duration::from_secs(wait),
                            stale_after: std::time::Duration::from_secs(stale_after),
                            anywhere,
                        })
                    }),
                EarthCmd::Verify {
                    dir,
                    trust_root,
                    allow_unsigned,
                    objects,
                    against,
                } => ocw_worldstore::trust::TrustConfig {
                    root_files: trust_root,
                    ..ocw_worldstore::trust::TrustConfig::for_build()
                }
                .trust_store()
                .and_then(|trust| {
                    earth_cmd::verify(&dir, &trust, allow_unsigned, objects)?;
                    if !against.is_empty() {
                        earth_cmd::verify_against(&dir, &trust, allow_unsigned, &against)?;
                    }
                    Ok(())
                }),
                EarthCmd::Publish {
                    earth,
                    to,
                    plan,
                    after,
                    dry_run,
                    trust_root,
                    allow_unsigned,
                } => earth_check(trust_root, allow_unsigned)
                    .and_then(|check| earth_publish_cmd(&earth, to.as_deref(), plan.as_deref(), after.as_deref(), dry_run, &check)),
                EarthCmd::Gc {
                    dir,
                    keep_newest,
                    keep_days,
                    keep,
                    min_age_h,
                    delete,
                    trust_root,
                    allow_unsigned,
                } => earth_check(trust_root, allow_unsigned).and_then(|check| {
                    let rule = earth_publish::GcRule {
                        keep_newest,
                        keep_days,
                        keep,
                        min_age: std::time::Duration::from_secs(min_age_h * 3600),
                    };
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs() as i64);
                    let r = earth_publish::gc(&dir, &rule, &check, delete, now)?;
                    let bytes: u64 = r.removable.iter().map(|(_, b)| b).sum();
                    println!(
                        "earth gc {}: kept versions {} (their files stay); not kept {}; {} file(s), {:.1} MB no kept version names{}; {} younger than {min_age_h} h left; every versions/ file stays",
                        dir.display(),
                        r.kept.join(", "),
                        if r.not_kept.is_empty() { "none".to_string() } else { r.not_kept.join(", ") },
                        r.removable.len(),
                        bytes as f64 / 1e6,
                        if delete { format!(": {} deleted", r.removed) } else { " (dry run: --delete removes them)".to_string() },
                        r.too_young
                    );
                    Ok(())
                }),
            };
            if let Err(e) = r {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Cmd::GridRoot {
            dir,
            key,
            version,
            latest,
        } => {
            let key = key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                })
            });
            if let Err(e) = grid_cmd::root(&dir, key.as_ref(), version.as_deref(), latest) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Cmd::Grid {
            world,
            out,
            version,
            measure,
            roads,
            piece,
            name,
        } => {
            let r = if measure {
                world.iter().try_for_each(|w| grid_cmd::measure(w))
            } else {
                let pieced = roads.as_deref().map(|r| grid_cmd::Pieced {
                    roads: r,
                    pieces: &piece,
                    name: name.clone(),
                });
                grid_cmd::run(&world, pieced, out.as_deref().expect("clap"), &version)
            };
            if let Err(e) = r {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Cmd::PlantsCheck {
            world,
            list,
            report_only,
            others,
        } => {
            if others {
                plants_cmd::others(&world);
            }
            plants_cmd::run(&world, list, report_only)
        }
        Cmd::ParkedCheck {
            world,
            list,
            report_only,
            threads,
        } => parked_cmd::run(&world, list, report_only, threads),
        Cmd::WallsCheck {
            world,
            list,
            report_only,
            strict,
        } => walls_cmd::run(&world, list, report_only, strict),
        Cmd::FencesCheck {
            world,
            list,
            report_only,
            stored,
        } => fences_cmd::run(&world, list, report_only, stored),
        Cmd::RoofsCheck { world, list, dump } => roofs_cmd::run(&world, list, dump.as_deref()),
        Cmd::Package {
            src,
            name,
            samples,
            margin_tiles,
            tiles_near_roads,
            land_tiles,
            landuse_cells,
            no_areas,
            water_detail,
            no_clean,
            bbox,
            origin,
            projection,
            time_zone,
            out,
            manifest,
            sign_key,
            profile,
            patch,
            strict_patch,
            dem_cache_mb,
            dem_spill_dir,
            roads,
            piece_margin_tiles,
        } => {
            // Read the patches and the key first: a bad patch or key should
            // not cost a whole build.
            let patches = patch_cmd::load_for_build(&patch, &out, &manifest, &name);
            let key = sign_key.map(|k| {
                ocw_worldstore::keys::read_signing_key(&k).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    std::process::exit(1);
                })
            });
            package(PackageArgs {
                src,
                name: name.clone(),
                samples,
                margin_tiles,
                tiles_near_roads,
                land_tiles,
                landuse_cells,
                no_areas,
                water_detail,
                no_clean,
                bbox,
                origin,
                projection,
                time_zone,
                out: out.clone(),
                patches,
                strict_patch,
                dem_cache_mb,
                dem_spill_dir,
                roads,
                piece_margin_tiles,
            });
            // The patches travel next to the package, recorded in its
            // manifest (spec 16H Q9).
            let placed = dist::place_patches(&out, &patch);
            stage("manifest + hash", || {
                let args = dist::ManifestArgs {
                    patches: Some(placed),
                    ..manifest.args(Some(name))
                };
                dist::write_manifest(&out, &args, key.as_ref());
            });
            print_stage_profile(profile.as_deref());
        }
        Cmd::Roads {
            src,
            name,
            bbox,
            origin,
            projection,
            time_zone,
            no_clean,
            samples,
            margin_tiles,
            tiles_near_roads,
            land_tiles,
            out,
            profile,
            dem_cache_mb,
            dem_spill_dir,
            block_km,
            contracts,
            ids,
            only_blocks,
            block_report,
            block_mode,
            block_margin,
            test_road_change,
        } => {
            if block_km.is_some() {
                road_blocks_cmd::enable(road_blocks_cmd::BlockLocal {
                    contracts,
                    ids,
                    only: only_blocks,
                    report: block_report,
                    local: block_mode == "local",
                    margin_m: block_margin,
                    test_change_way: test_road_change,
                });
            }
            let cover = tile_cover(tiles_near_roads, land_tiles);
            solved_roads(
                src,
                &name,
                bbox,
                origin,
                projection,
                time_zone,
                !no_clean,
                samples,
                (margin_tiles, cover),
                &out,
                dem_cache_mb,
                dem_spill_dir,
            );
            print_stage_profile(profile.as_deref());
        }
        Cmd::RoadsCompare {
            reference,
            local,
            rebuilt,
            rebuilt_report,
            blocks,
            json,
            profile_csv,
            profile_at,
        } => road_blocks_cmd::compare(
            &reference,
            &local,
            rebuilt.as_deref().zip(rebuilt_report.as_deref()),
            &blocks,
            json.as_deref(),
            profile_csv.as_deref().map(|f| {
                let at = profile_at.as_deref().map(|t| {
                    let v: Vec<f64> = t.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    match v[..] {
                        [e, n] => [e, n],
                        _ => {
                            eprintln!("--profile-at: {t:?} is no E,N");
                            std::process::exit(2);
                        }
                    }
                });
                (f, at)
            }),
        ),
        Cmd::Patch { command } => patch_cmd::run(command),
        Cmd::Recipe { command } => recipe_cmd::run(command),
        Cmd::Keys { command } => match command {
            KeysCmd::InitRoot { name, dir } => dist::keys_init_root(&name, dir),
            KeysCmd::InitUser { name, dir, days } => dist::keys_init_user(&name, dir, days),
            KeysCmd::Fingerprint { file } => dist::keys_fingerprint(&file),
            KeysCmd::NewSigning {
                name,
                root,
                days,
                out,
            } => dist::keys_new_signing(root, &name, days, out),
        },
        Cmd::Sign {
            package,
            key,
            manifest,
        } => dist::sign(&package, &key, &manifest.args(None)),
        Cmd::Verify {
            package,
            trust_root,
            no_dev_root,
            allow_unsigned,
        } => {
            dist::verify(&package, trust_root, !no_dev_root, allow_unsigned);
            plants_cmd::enforce(&package);
            walls_cmd::enforce(&package);
            roofs_cmd::report(&package);
        }
        Cmd::Catalogue {
            dir,
            key,
            root,
            mirror_url,
            mirror_github,
        } => catalogue_cmd::run(catalogue_cmd::Args {
            dir,
            key,
            root,
            mirror_url,
            mirror_github,
        }),
        Cmd::Serve { dir, bind } => catalogue_cmd::serve(&dir, &bind),
        Cmd::Publish { package, out } => {
            plants_cmd::enforce(&package);
            walls_cmd::enforce(&package);
            roofs_cmd::report(&package);
            dist::publish(&package, &out)
        }
        Cmd::Diff { old, new } => dist::diff(&old, &new),
        Cmd::Gpx {
            world,
            gpx: file,
            name,
            out,
            route_file,
            dry_run,
        } => gpx(world, file, name, out, route_file, dry_run),
        Cmd::Routes {
            world,
            from,
            remove,
            export_gpx,
            export_dir,
        } => routes(world, from, remove, export_gpx, export_dir),
        Cmd::Route {
            world: Some(world),
            from,
            to,
            name,
            gpx,
            ..
        } => {
            let (name, from, to) = gpx_ends(gpx.as_deref(), name, from, to);
            package_route(world, from, to, name)
        }
        Cmd::Route {
            src,
            from,
            to,
            name,
            margin,
            out,
            bbox,
            origin,
            projection,
            no_clean,
            world: None,
            gpx,
        } => {
            let (name, from, to) = gpx_ends(gpx.as_deref(), name, from, to);
            route(RouteArgs {
                src,
                from,
                to,
                name,
                margin,
                out,
                bbox,
                origin,
                projection,
                no_clean,
            })
        }
        Cmd::GpxRoutes {
            world,
            dir,
            dry_run,
        } => gpx_routes(&world, &dir, dry_run),
        Cmd::RouteIndex {
            world,
            gpx_dir,
            grid,
            out,
            key,
        } => {
            if world.len() != gpx_dir.len() {
                eprintln!(
                    "error: {} --world but {} --gpx-dir: give each world its folder",
                    world.len(),
                    gpx_dir.len()
                );
                std::process::exit(1);
            }
            if let Err(e) = route_index_cmd::run(route_index_cmd::Args {
                worlds: world.into_iter().zip(gpx_dir).collect(),
                grids: grid,
                out,
                key,
            }) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Cmd::Graph {
            src,
            bbox,
            svg,
            svg_grade,
            probe,
        } => {
            let region = match bbox {
                Some(r) => r,
                None => load_region(&src.poly),
            };
            let t = Instant::now();
            let osm = read_osm(&src.pbf, &region);
            let read_s = t.elapsed().as_secs_f64();
            let (mut graph, stats) = build_road_graph(&osm, &region);
            println!(
                "read {} extract(s) ({} nodes, {} highway ways) in {read_s:.2} s",
                src.pbf.len(),
                osm.nodes.len(),
                osm.ways.len()
            );
            println!("{stats:#?}");
            let dem = load_dem(&src, &region);
            if !dem.tiles.is_empty() || !dem.grids.is_empty() {
                let p = add_profiles(&mut graph, &dem, &region.projection());
                println!(
                    "elevation: {:.0}-{:.0} m, steepest 25 m {:.1} %, {} bridges/tunnels, {} edges partly outside the DEM",
                    p.min_m,
                    p.max_m,
                    p.max_grade * 100.0,
                    p.bridges_tunnels,
                    p.missing_dem
                );
                println!(
                    "suspicious segments (raw DEM much steeper than allowed): {}",
                    p.suspicious.len()
                );
                for s in p.suspicious.iter().take(8) {
                    let e = &graph.edges[s.edge];
                    println!(
                        "  {:<24} {:?} {:4.0} m  raw {:5.1} %  smoothed {:5.1} %  ends {:.0}/{:.0} m  https://www.openstreetmap.org/way/{}",
                        s.name.as_deref().unwrap_or("(unnamed)"),
                        e.class,
                        e.length_m(),
                        s.raw_grade * 100.0,
                        s.smoothed_grade * 100.0,
                        e.profile[0],
                        e.profile.last().copied().unwrap_or_default(),
                        e.osm_way
                    );
                }
                let over = graph
                    .edges
                    .iter()
                    .filter(|e| {
                        ocw_worldgen::profile::grade_limit(e.class).is_some_and(|lim| {
                            ocw_worldgen::profile::steepest(&e.profile, 1) > lim + 0.01
                        })
                    })
                    .count();
                println!(
                    "edges above their class limit: {over} of {}",
                    graph.edges.len()
                );
            }
            if let Some((px, pz)) = probe {
                println!("roads within 40 m of {px},{pz}:");
                for e in &graph.edges {
                    let (mut best, mut at) = (f64::INFINITY, 0.0);
                    let mut walked = 0.0;
                    for w in e.points.windows(2) {
                        let (a, b) = (w[0], w[1]);
                        let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
                        let t = if len > 0.0 {
                            (((px - a[0]) * (b[0] - a[0]) + (pz - a[1]) * (b[1] - a[1]))
                                / (len * len))
                                .clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let c = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                        let d = ((px - c[0]).powi(2) + (pz - c[1]).powi(2)).sqrt();
                        if d < best {
                            best = d;
                            at = walked + len * t;
                        }
                        walked += len;
                    }
                    if best <= 40.0 {
                        println!(
                            "  {:5.1} m  {:?} {:<22} bridge {} tunnel {}  road height {:.1} m  way {}  edge {}\n         {:.0} m long, v{} {:.1} m -> v{} {:.1} m, steepest {:.1} %",
                            best,
                            e.class,
                            e.name.as_deref().unwrap_or("-"),
                            e.bridge,
                            e.tunnel,
                            e.height_at(at).unwrap_or(f64::NAN),
                            e.osm_way,
                            e.id.0,
                            e.length_m(),
                            e.from.0,
                            e.profile.first().copied().unwrap_or(f64::NAN),
                            e.to.0,
                            e.profile.last().copied().unwrap_or(f64::NAN),
                            100.0 * ocw_worldgen::profile::steepest(&e.profile, 1)
                        );
                    }
                }
                let (lat, lon) = region.projection().unproject([px, pz]);
                println!(
                    "  DEM there: {:.1} m  ({lat:.5}, {lon:.5})",
                    dem.elevation(lat, lon).unwrap_or(f64::NAN)
                );
            }
            println!("total {:.2} s", t.elapsed().as_secs_f64());
            if let Some(path) = svg {
                let title = format!(
                    "{}: {} edges, {:.0} km, {} dead ends, {} boundary  (© OpenStreetMap contributors)",
                    src.pbf[0]
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("region"),
                    stats.edges,
                    stats.length_km,
                    stats.dead_end_edges,
                    stats.boundary_edges
                );
                std::fs::write(
                    &path,
                    graph_svg_with(&graph, 1400.0, &title, Colouring::Class),
                )
                .expect("write svg");
                println!("map: {}", path.display());
            }
            if let Some(path) = svg_grade {
                let title =
                    "Gradient of the smoothed road profiles (© OpenStreetMap contributors, SRTM)";
                std::fs::write(
                    &path,
                    graph_svg_with(&graph, 1400.0, title, Colouring::Grade),
                )
                .expect("write svg");
                println!("gradient map: {}", path.display());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Packages get the zone of their region (spec §14 Phase 9).
    #[test]
    fn packages_get_their_regions_time_zone() {
        assert_eq!(
            package_time_zone(None, (47.15, 9.55)).unwrap(),
            "Europe/Vaduz"
        );
        assert_eq!(
            package_time_zone(None, (47.92, 7.96)).unwrap(),
            "Europe/Berlin"
        );
        assert_eq!(
            package_time_zone(Some("Europe/Zurich".into()), (47.15, 9.55)).unwrap(),
            "Europe/Zurich"
        );
        assert_eq!(
            package_time_zone(None, (28.27, -16.55)).unwrap(),
            "Atlantic/Canary",
            "Tenerife"
        );
        assert!(package_time_zone(Some("Europe/Atlantis".into()), (0.0, 0.0)).is_err());
    }

    #[test]
    fn dem_tiles_cover_the_box_on_the_lgl_lattice() {
        let utm = ocw_worldgen::crs::Crs::UtmNorth(32);
        // Around the Feldberg: the LGL tile 425_5302 (2 km, odd east).
        let (lat, lon) = utm.inverse(426_000.0, 5_303_000.0);
        let b = Region::bbox(lat - 0.001, lon - 0.001, lat + 0.001, lon + 0.001);
        assert_eq!(dem_tiles(utm, &b, 2000.0, (1000.0, 0.0)), vec![(425, 5302)]);
        let tiles = dem_tiles(utm, &b, 1000.0, (0.0, 0.0));
        assert!(tiles.contains(&(426, 5303)) && tiles.contains(&(425, 5302)));
        assert_eq!(tiles.len(), 4);
    }

    #[test]
    fn steep_roads_uses_only_the_requested_elevations() {
        let parse = |extra: &[&str]| {
            Cli::try_parse_from(
                [
                    "world-builder",
                    "steep-roads",
                    "--world",
                    "w",
                    "--out",
                    "r.tsv",
                ]
                .into_iter()
                .chain(extra.iter().copied()),
            )
        };
        assert!(parse(&[]).is_err());
        assert!(parse(&["--no-dem", "--hgt", "a.hgt"]).is_err());
        assert!(parse(&["--dem", "a", "--no-dem"]).is_err());
        assert!(parse(&["--no-dem", "--dem-cell", "5"]).is_err());
        assert!(parse(&["--no-dem"]).is_ok());
        assert!(parse(&["--hgt", "a.hgt"]).is_ok());
        let Cmd::SteepRoads { hgt, dem, .. } = parse(&["--dem", "first", "--dem", "second"])
            .unwrap()
            .command
        else {
            panic!()
        };
        assert!(hgt.is_empty());
        assert_eq!(dem, [PathBuf::from("first"), PathBuf::from("second")]);
    }

    #[test]
    fn source_args_merge_extracts_and_dems() {
        let cli = Cli::try_parse_from([
            "world-builder",
            "package",
            "--pbf",
            "a.pbf",
            "--pbf",
            "b.pbf",
            "--poly",
            "a.poly",
            "--dem",
            "data/dgm1",
            "--dem-cell",
            "4",
            "--dem-attribution",
            "lgl-dgm1",
            "--dem-attribution",
            "srtm",
        ])
        .unwrap();
        let Cmd::Package { src, manifest, .. } = cli.command else {
            panic!("package");
        };
        assert_eq!(src.pbf.len(), 2);
        assert_eq!(src.poly.len(), 1);
        assert_eq!(src.hgt, vec![PathBuf::from("data/pilot/N47E009.hgt")]);
        assert_eq!(src.dem_cell, Some(4.0));
        assert_eq!(manifest.dem_attribution, vec!["lgl-dgm1", "srtm"]);
    }

    /// The region driver's pass 1 (scripts/two-pass/step.sh, spec 4.7 *One
    /// build driver*) cuts the region to the config's box: `roads --bbox`
    /// with the cover arguments the pieces share.
    #[test]
    fn roads_takes_the_region_box() {
        let cli = Cli::try_parse_from([
            "world-builder",
            "roads",
            "--bbox",
            "48.75,8.38,48.85,8.54",
            "--projection",
            "utm",
            "--land-tiles",
            "--origin",
            "28.29,-16.52",
            "--out",
            "r.ocwroads",
        ])
        .unwrap();
        let Cmd::Roads {
            bbox,
            land_tiles,
            origin,
            ..
        } = cli.command
        else {
            panic!("roads");
        };
        assert!(bbox.is_some(), "roads --bbox");
        assert!(land_tiles);
        assert_eq!(origin, Some((28.29, -16.52)));
        let Cmd::Roads { bbox, .. } =
            Cli::try_parse_from(["world-builder", "roads", "--out", "r.ocwroads"])
                .unwrap()
                .command
        else {
            panic!("roads");
        };
        assert!(bbox.is_none(), "without --bbox: the whole --poly region");
    }

    /// World patches (spec §14 Phase 16 16C): a stack on `package`, and
    /// `patch check`.
    #[test]
    fn patch_arguments() {
        let cli = Cli::try_parse_from([
            "world-builder",
            "package",
            "--patch",
            "a.ocwpatch",
            "--patch",
            "b.ocwpatch",
            "--strict-patch",
        ])
        .unwrap();
        let Cmd::Package {
            patch,
            strict_patch,
            ..
        } = cli.command
        else {
            panic!("package");
        };
        assert!(strict_patch, "16H Q7 (a)");
        let Cmd::Package { strict_patch, .. } = Cli::try_parse_from(["world-builder", "package"])
            .unwrap()
            .command
        else {
            panic!("package");
        };
        assert!(!strict_patch, "users' builds only warn");
        assert_eq!(
            patch,
            vec![PathBuf::from("a.ocwpatch"), PathBuf::from("b.ocwpatch")]
        );
        let cli = Cli::try_parse_from([
            "world-builder",
            "patch",
            "check",
            "--world",
            "w.ocwpkg",
            "a.ocwpatch",
            "--pbf",
            "x.pbf",
        ])
        .unwrap();
        let Cmd::Patch {
            command: patch_cmd::PatchCmd::Check { world, patch, pbf },
        } = cli.command
        else {
            panic!("patch check");
        };
        assert_eq!(world, PathBuf::from("w.ocwpkg"));
        assert_eq!(patch.len(), 1);
        assert_eq!(pbf.len(), 1);
        assert!(Cli::try_parse_from(["world-builder", "patch", "check", "--world", "w"]).is_err());
    }

    #[test]
    fn dem_tiles_outside_the_box_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("t.tif");
        GridTile {
            crs: ocw_worldgen::crs::Crs::UtmNorth(32),
            cell: 1.0,
            x0: 425_000.0,
            y0: 5_303_000.0,
            nx: 4,
            ny: 4,
            data: vec![1.0; 16],
        }
        .write_geotiff(&f)
        .unwrap();
        assert!(
            read_dem_tile(&f, (10.0, 10.0, 10.1, 10.1), None)
                .unwrap()
                .is_none()
        );
        let t = read_dem_tile(&f, (47.8, 7.9, 47.9, 8.1), Some(2.0))
            .unwrap()
            .unwrap();
        assert_eq!((t.nx, t.cell), (2, 2.0));
        assert!(read_dem_tile(&f, (47.8, 7.9, 47.9, 8.1), Some(1.5)).is_err());
        assert_eq!(dem_files(&[dir.path().to_path_buf()]), vec![f]);
    }

    #[test]
    fn bbox_parsing() {
        let r = parse_bbox("47.04, 9.47,47.28,9.64").unwrap();
        assert_eq!((r.min_lat, r.max_lon), (47.04, 9.64));
        assert!(parse_bbox("1,2,3").is_err());
        assert!(parse_bbox("47.3,9.47,47.28,9.64").is_err());
        assert!(parse_bbox("a,b,c,d").is_err());
        assert_eq!(parse_latlon("47.1, 9.5"), Ok((47.1, 9.5)));
        assert!(parse_latlon("95,9").is_err());
        assert!(parse_latlon("47.1").is_err());
    }
}
