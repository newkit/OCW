//! `world-builder route-index` (spec 2.7 *The route library*, 4.7.1
//! *Routes*, 4.7.4 *The route list in the root*): a route library tree –
//! `OUT/<id>/<version>/route.gpx` and `OUT/routes.json`, signed with the
//! key given (unsigned without; the apps refuse an unsigned one from the
//! network) – from any number of worlds in one call:
//!
//! - `--world ID --gpx-dir DIR` (repeatable pairs): the GPX files of a
//!   folder, ridden on the world ID. ID may be `grid:PATH/root.json[#ZONE]`:
//!   the grid world's id ([`ocw_world::grid::world_id`]), the same the apps
//!   name that grid by.
//! - `--grid PATH/root.json[#ZONE]` (repeatable): the routes of a grid
//!   version's zone (every zone without `#ZONE`) from the route list of its
//!   signed root, each written as a GPX file made from the route's edges in
//!   the version's graph blocks (beside the root), on the grid's world id.
//!
//! Each route becomes `<world id's last segment>/<file stem or slug>`
//! (`europe/liechtenstein` + `vaduz-malbun.gpx` → `liechtenstein/
//! vaduz-malbun`; `grid/32n/black-forest-north` + `kandel` →
//! `black-forest-north/kandel`), so two areas of one zone never share ids.
//! An index already in OUT is read first: the routes of the worlds not
//! written now stay, a route whose file is unchanged keeps its version, a
//! changed one gets the next version (versions never change their bytes).

use std::path::{Path, PathBuf};

use ocw_world::matching::roundtrip;
use ocw_worldstore::route_library::{LibraryRoute, ROUTES_FILE, RouteIndex};

pub struct Args {
    /// (world id or `grid:ROOT[#ZONE]`, GPX folder).
    pub worlds: Vec<(String, PathBuf)>,
    /// Grid roots (`PATH/root.json[#ZONE]`).
    pub grids: Vec<String>,
    pub out: PathBuf,
    pub key: Option<PathBuf>,
}

/// Climbing of a track from its elevations (m; 0 without them), over a
/// 2 m dead band against GPS noise.
fn climb_m(gpx: &ocw_world::gpx::Gpx) -> f64 {
    let mut climb = 0.0;
    let mut base: Option<f64> = None;
    for e in gpx.points.iter().filter_map(|p| p.ele) {
        match base {
            None => base = Some(e),
            Some(b) if e > b + 2.0 => {
                climb += e - b;
                base = Some(e);
            }
            Some(b) if e < b - 2.0 => base = Some(e),
            Some(_) => {}
        }
    }
    climb
}

/// A grid root spec taken apart: the version's folder and the zone.
fn grid_dir(spec: &str) -> Result<(PathBuf, Option<String>), String> {
    use ocw_worldstore::stream::grid::{IndexKind, source_of};
    match source_of(spec) {
        Some(s) if s.kind == IndexKind::Root => {
            let dir = if s.dir.is_empty() { "." } else { &s.dir };
            Ok((PathBuf::from(dir), s.zone))
        }
        _ => Err(format!(
            "{spec}: not a grid version's root (PATH/root.json[#ZONE])"
        )),
    }
}

/// A zone of a grid root: its entry with its blocks, the root's zone with
/// its route list, and the world id.
type GridZone = (
    ocw_world::grid::files::ZoneEntry,
    ocw_world::grid::root::RootZone,
    String,
);

/// The zones of a grid root a spec names, with the version's folder.
fn grid_zones(spec: &str) -> Result<(PathBuf, Vec<GridZone>), String> {
    let (dir, zone) = grid_dir(spec)?;
    let (opened, grid) =
        crate::grid_cmd::read_root(&dir, &ocw_world::manifest::TrustStore::default())?;
    let grid = grid.ok_or_else(|| format!("{spec}: the root lists no zone"))?;
    let sha = opened.sha256.to_string();
    let mut out = Vec::new();
    for z in &opened.root.zones {
        if zone.as_ref().is_some_and(|want| *want != z.zone) {
            continue;
        }
        let entry = grid
            .zone(&z.zone)
            .cloned()
            .ok_or_else(|| format!("{spec}: zone {} is in no block manifest", z.zone))?;
        let id = ocw_world::grid::world_id(&ocw_world::grid::GridWorldName {
            zone: &z.zone,
            name: &z.name,
            version: &opened.root.version,
            root_sha256: Some(&sha),
        });
        out.push((entry, z.clone(), id));
    }
    if out.is_empty() {
        return Err(format!("{spec}: no zone {}", zone.unwrap_or_default()));
    }
    Ok((dir, out))
}

/// The world id of `--world`: itself, or a grid's (`grid:ROOT[#ZONE]`, one
/// zone).
fn world_of(arg: &str) -> Result<String, String> {
    let Some(spec) = arg.strip_prefix("grid:") else {
        ocw_worldstore::catalogue::check_path(arg)?;
        return Ok(arg.to_string());
    };
    let (_, zones) = grid_zones(spec)?;
    match zones.as_slice() {
        [(_, _, id)] => Ok(id.clone()),
        _ => Err(format!("{spec}: several zones; name one with #ZONE")),
    }
}

/// The routes being written and the index they go into.
struct Library<'a> {
    out: &'a Path,
    old: Option<RouteIndex>,
    routes: Vec<LibraryRoute>,
}

impl Library<'_> {
    /// Writes the route file `bytes` as the route `id` of `world`.
    fn add(
        &mut self,
        id: String,
        world: &str,
        name: String,
        bytes: &[u8],
        length_m: f64,
        climb_m: f64,
    ) -> Result<(), String> {
        if self.routes.iter().any(|r| r.id == id) {
            return Err(format!("route id {id} twice (two files with one name?)"));
        }
        let sha256 = ocw_world::manifest::sha256(bytes).to_string();
        let before = self.old.as_ref().and_then(|o| o.route(&id));
        let version = match before {
            Some(b) if b.sha256 == sha256 => b.version,
            Some(b) => b.version + 1,
            None => 1,
        };
        let r = LibraryRoute {
            path: LibraryRoute::standard_path(&id, version),
            id,
            version,
            world: world.to_string(),
            name,
            length_m: (length_m * 10.0).round() / 10.0,
            climb_m: climb_m.round(),
            sha256,
            size: bytes.len() as u64,
        };
        let dest = self.out.join(&r.path);
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&dest, bytes).map_err(|e| format!("{}: {e}", dest.display()))?;
        println!(
            "{} v{}: {} ({:.2} km, {:.0} m up, {}) -> {}",
            r.id,
            r.version,
            r.name,
            r.length_m / 1000.0,
            r.climb_m,
            r.world,
            dest.display()
        );
        self.routes.push(r);
        Ok(())
    }
}

fn short(world: &str) -> String {
    world.rsplit('/').next().unwrap_or(world).to_string()
}

/// The GPX files of a folder as routes of `world`.
fn add_gpx_dir(lib: &mut Library, world: &str, gpx_dir: &Path) -> Result<(), String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(gpx_dir)
        .map_err(|e| format!("{}: {e}", gpx_dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("gpx")))
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(format!("{}: no GPX files", gpx_dir.display()));
    }
    for file in &files {
        let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let text = String::from_utf8_lossy(&bytes);
        let gpx =
            ocw_world::gpx::Gpx::parse(&text).map_err(|e| format!("{}: {e}", file.display()))?;
        let stem = file
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let name = gpx.name.clone().unwrap_or_else(|| stem.clone());
        lib.add(
            format!("{}/{stem}", short(world)),
            world,
            name,
            &bytes,
            gpx.length_m(),
            climb_m(&gpx),
        )?;
    }
    Ok(())
}

/// The routes of a grid root's zones (their route lists), each as a GPX
/// file made from its edges in the version's graph blocks.
fn add_grid(lib: &mut Library, spec: &str) -> Result<Vec<String>, String> {
    let (dir, zones) = grid_zones(spec)?;
    let mut worlds = Vec::new();
    for (entry, rz, world) in zones {
        if rz.routes.is_empty() {
            return Err(format!(
                "{spec}: zone {} has no route list in its root (signed before v9.97: run world-builder grid-routes first)",
                rz.zone
            ));
        }
        let blocks = crate::grid_cmd::read_blocks(&dir, &entry)?;
        let a = ocw_world::grid::assemble::assemble(&entry, &blocks)?;
        let base = a.package.base();
        let graph = base
            .graph
            .clone()
            .ok_or_else(|| format!("{spec}: zone {} has no road graph", rz.zone))?;
        let net = ocw_world::RoadNetwork::new(graph);
        let proj = ocw_world::geo::Projection::Utm(entry.frame()?);
        for listed in &rz.routes {
            let r = base
                .routes
                .iter()
                .find(|r| r.name == listed.name)
                .ok_or_else(|| {
                    format!(
                        "{spec}: route {:?} of the list is in no graph block",
                        listed.name
                    )
                })?;
            if let Some(want) = &listed.edges_sha256
                && ocw_world::grid::routes::edges_fingerprint(r) != *want
            {
                return Err(format!(
                    "{spec}: route {:?} in the blocks is not the one the root lists (its edges differ)",
                    listed.name
                ));
            }
            let plan = r
                .resolve(&net)
                .map_err(|e| format!("{spec}: route {:?}: {e:?}", listed.name))?;
            let text = roundtrip::route_gpx(&plan, &net, &proj, &listed.name);
            check_round_trip(spec, r, &net, &proj)?;
            lib.add(
                format!("{}/{}", short(&world), listed.slug),
                &world,
                listed.name.clone(),
                text.as_bytes(),
                listed.length_km * 1000.0,
                listed.climb_m,
            )?;
        }
        worlds.push(world);
    }
    Ok(worlds)
}

/// A library route's GPX must match back onto the edges it was made from
/// (spec 2.7 *The route library*): the same edge sequence, else an error
/// naming the first step that differs; the same edges with other metres
/// (an off-road part's points, a mid-edge end rounded) only a note.
fn check_round_trip(
    spec: &str,
    r: &ocw_world::GraphRoute,
    net: &ocw_world::RoadNetwork,
    proj: &ocw_world::geo::Projection,
) -> Result<(), String> {
    let rt = roundtrip::round_trip(r, net, proj).map_err(|e| {
        format!(
            "{spec}: route {:?}: its GPX does not match back onto the grid: {e}",
            r.name
        )
    })?;
    if !rt.same_edges {
        let (k, want, got) = rt.first_difference(r).unwrap_or_default();
        return Err(format!(
            "{spec}: route {:?}: its GPX matches back onto other edges (step {k}: {want} in the route, {got} matched)\n{}",
            r.name, rt.summary
        ));
    }
    if !rt.same_sha {
        println!(
            "note: route {:?}: its GPX matches back onto the same edges, the metres along them differ (edges_sha256 differs)",
            r.name
        );
    }
    Ok(())
}

pub fn run(a: Args) -> Result<(), String> {
    if a.worlds.is_empty() && a.grids.is_empty() {
        return Err("nothing to index: give --world ID --gpx-dir DIR and / or --grid ROOT".into());
    }
    let index_path = a.out.join(ROUTES_FILE);
    let old: Option<RouteIndex> = match std::fs::read(&index_path) {
        Ok(b) => Some(
            ocw_worldstore::route_library::read(&b)
                .map_err(|e| format!("{}: {e}", index_path.display()))?
                .index,
        ),
        Err(_) => None,
    };
    let mut lib = Library {
        out: &a.out,
        old,
        routes: Vec::new(),
    };
    let mut written: Vec<String> = Vec::new();
    for (w, dir) in &a.worlds {
        let world = world_of(w)?;
        add_gpx_dir(&mut lib, &world, dir)?;
        written.push(world);
    }
    for g in &a.grids {
        written.extend(add_grid(&mut lib, g)?);
    }
    // The other worlds' routes of the index already there stay.
    let mut routes: Vec<LibraryRoute> = lib
        .old
        .as_ref()
        .map(|o| {
            o.routes
                .iter()
                .filter(|r| !written.contains(&r.world))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    routes.append(&mut lib.routes);
    routes.sort_by(|x, y| x.id.cmp(&y.id));
    let index = RouteIndex::new(ocw_worldstore::now_unix_s(), routes);
    index.check()?;
    let text = match &a.key {
        Some(k) => {
            let key = ocw_worldstore::keys::read_signing_key(k)?;
            index.to_signed_json(&key)
        }
        None => {
            eprintln!("warning: routes.json unsigned (no --key): the apps refuse it");
            index.to_unsigned_json()
        }
    };
    std::fs::create_dir_all(&a.out).map_err(|e| format!("{}: {e}", a.out.display()))?;
    std::fs::write(&index_path, text).map_err(|e| format!("{}: {e}", index_path.display()))?;
    println!(
        "{}: {} route(s) of {} world(s){}",
        index_path.display(),
        index.routes.len(),
        {
            let mut w: Vec<&str> = index.routes.iter().map(|r| r.world.as_str()).collect();
            w.sort();
            w.dedup();
            w.len()
        },
        if a.key.is_some() { ", signed" } else { "" }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn climb_counts_rises_over_the_dead_band() {
        let p = |ele: f64| ocw_world::gpx::GpxPoint {
            lat: 47.0,
            lon: 9.0,
            ele: Some(ele),
        };
        let g = ocw_world::gpx::Gpx {
            name: None,
            points: [100.0, 101.0, 100.5, 110.0, 105.0, 120.0]
                .into_iter()
                .map(p)
                .collect(),
            segments: Vec::new(),
        };
        assert!((climb_m(&g) - 25.0).abs() < 1e-9, "{}", climb_m(&g));
    }

    /// A made-up grid version of one zone (32N) in `dir`: a road of 4.8 km
    /// in two graph blocks with the route "Lake Loop" on it, its root
    /// signed by a made-up key.
    fn grid(dir: &Path, name: &str, easting0: f64) {
        grid_with(dir, name, easting0, ocw_world::graph::Oneway::No);
    }

    /// [`grid`] with the road's one-way rule `oneway`.
    fn grid_with(dir: &Path, name: &str, easting0: f64, oneway: ocw_world::graph::Oneway) {
        use ocw_world::geo::{Projection, UtmFrame, UtmZone};
        use ocw_world::graph::{Edge, EdgeId, RoadClass, RoadGraph, VertexId};
        use ocw_world::graph_route::{GraphRoute, RouteStep};
        use ocw_world::grid::{files, root};
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
        let graph = RoadGraph {
            vertices: vec![[100.0, 500.0], [4900.0, 500.0]],
            edges: vec![Edge {
                id: EdgeId(7),
                from: VertexId(0),
                to: VertexId(1),
                points: vec![[100.0, 500.0], [2500.0, 500.0], [4900.0, 500.0]],
                class: RoadClass::Secondary,
                name: Some("Seestrasse".into()),
                width_m: 6.0,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway,
                bike: Default::default(),
                osm_way: 1,
                profile: Vec::new(),
            }],
            boundary_vertices: Default::default(),
        };
        let mut pkg = ocw_world::WorldPackage {
            name: name.into(),
            origin: (47.14, 9.52),
            tile_size_m: 1000.0,
            samples: 3,
            tiles: Default::default(),
            graph: Some(graph.into()),
            landuse: None,
            buildings: None,
            bridges: None,
            routes: vec![GraphRoute {
                name: "Lake Loop".into(),
                is_loop: false,
                off_road: Default::default(),
                steps: vec![RouteStep::Edge {
                    id: EdgeId(7),
                    from_m: 0.0,
                    to_m: 4800.0,
                }],
            }],
            region: None,
            time_zone: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        };
        pkg.set_projection(Projection::Utm(UtmFrame {
            zone: UtmZone::new(32, false).unwrap(),
            easting0,
            northing0: 5_232_000.0,
        }));
        let pkg = ocw_world::WorldPackage::from_bytes(&pkg.to_bytes()).unwrap();
        let (zone, grid_files) = files::grid_files(&pkg).unwrap();
        assert_eq!(zone.blocks.len(), 2, "the road crosses a block line");
        let index = files::GridIndex {
            format: files::INDEX_FORMAT,
            version: "fictional-1".into(),
            source: pkg.name.clone(),
            zones: vec![zone],
        };
        let now = ocw_worldstore::now_unix_s();
        let rk = RootKeyPair::from_seed("Route index test root", [81; 32]);
        let cert = rk.certify(
            "route index",
            SigningKeyPair::public_key_of([82; 32]),
            now - 3600,
            now + 86_400,
        );
        let key = SigningKeyPair::new([82; 32], cert).unwrap();
        let built = root::build(Some(&index), None, "fictional-1", now - 60).unwrap();
        for (p, b) in grid_files.iter().chain(built.files.iter()) {
            let f = dir.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b).unwrap();
        }
        std::fs::write(
            dir.join(root::ROOT_FILE),
            root::to_signed_json(&built.root, &key),
        )
        .unwrap();
    }

    /// `route-index` on two grids of one zone (spec 4.7.4 *The world id
    /// of a grid*): the same route name in both, two world ids and two
    /// route ids – no collision; each GPX file made from the blocks is the
    /// route (its length within the UTM scale).
    #[test]
    fn two_grids_of_one_zone_index_without_collisions() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("valley"), tmp.path().join("hills"));
        grid(&a, "Fictional Valley", 766_000.0);
        grid(&b, "Bea's Hills", 700_000.0);
        let out = tmp.path().join("routes");
        run(Args {
            worlds: Vec::new(),
            grids: vec![
                format!("{}/root.json", a.display()),
                format!("{}/root.json#32N", b.display()),
            ],
            out: out.clone(),
            key: None,
        })
        .unwrap();
        let index =
            ocw_worldstore::route_library::read(&std::fs::read(out.join(ROUTES_FILE)).unwrap())
                .unwrap()
                .index;
        index.check().unwrap();
        let got: Vec<(&str, &str, &str)> = index
            .routes
            .iter()
            .map(|r| (r.id.as_str(), r.world.as_str(), r.name.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("bea-s-hills/lake-loop", "grid/32n/bea-s-hills", "Lake Loop"),
                (
                    "fictional-valley/lake-loop",
                    "grid/32n/fictional-valley",
                    "Lake Loop"
                ),
            ]
        );
        for r in &index.routes {
            assert!((r.length_m - 4800.0).abs() < 1.0, "{r:?}");
            let gpx = std::fs::read_to_string(out.join(&r.path)).unwrap();
            let g = ocw_world::gpx::Gpx::parse(&gpx).unwrap();
            // On the ellipsoid: the grid's metres are UTM's (scale factor up to
            // 1.0010 this far from the central meridian).
            assert!(
                (g.length_m() - 4800.0).abs() < 4800.0 * 0.005,
                "{}",
                g.length_m()
            );
            assert!(g.points.len() > 400, "a point every 10 m");
        }
        // `--world grid:ROOT` names the same world: a second call with a
        // GPX folder for the valley replaces only the valley's routes.
        let gpx = tmp.path().join("gpx");
        std::fs::create_dir_all(&gpx).unwrap();
        let first = std::fs::read_to_string(out.join(&index.routes[1].path)).unwrap();
        std::fs::write(gpx.join("shore.gpx"), first.replace("Lake Loop", "Shore")).unwrap();
        run(Args {
            worlds: vec![(format!("grid:{}/root.json", a.display()), gpx)],
            grids: Vec::new(),
            out: out.clone(),
            key: None,
        })
        .unwrap();
        let index =
            ocw_worldstore::route_library::read(&std::fs::read(out.join(ROUTES_FILE)).unwrap())
                .unwrap()
                .index;
        assert_eq!(
            index
                .routes
                .iter()
                .map(|r| (r.id.as_str(), r.world.as_str()))
                .collect::<Vec<_>>(),
            [
                ("bea-s-hills/lake-loop", "grid/32n/bea-s-hills"),
                ("fictional-valley/shore", "grid/32n/fictional-valley"),
            ]
        );
    }

    /// `grid-routes` adds the list to a root signed before v9.97: the
    /// same version, blocks and manifests, the route list from the
    /// blocks, signed again.
    #[test]
    fn grid_routes_adds_the_list_to_an_old_root() {
        use ocw_world::grid::root;
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair};
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("v1");
        grid(&dir, "Fictional Valley", 766_000.0);
        // As a root of before: no list.
        let (opened, _) =
            crate::grid_cmd::read_root(&dir, &ocw_world::manifest::TrustStore::default()).unwrap();
        assert_eq!(opened.root.zones[0].routes.len(), 1, "grid cut lists it");
        let mut old = opened.root.clone();
        old.zones[0].routes.clear();
        let now = ocw_worldstore::now_unix_s();
        let rk = RootKeyPair::from_seed("Route index test root", [81; 32]);
        let cert = rk.certify(
            "route index",
            SigningKeyPair::public_key_of([82; 32]),
            now - 3600,
            now + 86_400,
        );
        let key = SigningKeyPair::new([82; 32], cert).unwrap();
        let old_json = root::to_signed_json(&old, &key);
        assert!(!old_json.contains("\"routes\""), "{old_json}");
        std::fs::write(dir.join(root::ROOT_FILE), &old_json).unwrap();
        let e = run(Args {
            worlds: Vec::new(),
            grids: vec![format!("{}/root.json", dir.display())],
            out: tmp.path().join("routes"),
            key: None,
        })
        .unwrap_err();
        assert!(e.contains("grid-routes"), "{e}");
        crate::grid_cmd::add_routes(&dir, &key, None).unwrap();
        let trust = ocw_world::manifest::TrustStore::new([rk.public()]);
        let bytes = std::fs::read(dir.join(root::ROOT_FILE)).unwrap();
        let new = root::open_root(
            &bytes,
            &trust,
            now,
            ocw_world::manifest::UnsignedPolicy::Refuse,
        )
        .unwrap();
        assert!(new.trust.is_trusted());
        let z = &new.root.zones[0];
        assert_eq!(z.routes.len(), 1);
        let r = &z.routes[0];
        assert_eq!(
            (r.name.as_str(), r.slug.as_str()),
            ("Lake Loop", "lake-loop")
        );
        assert!((r.length_km - 4.8).abs() < 1e-9, "{r:?}");
        assert_eq!(r.start_block, "32N/752/5216/16");
        assert!(r.edges_sha256.is_some());
        assert_eq!(new.root.version, old.version);
        assert_eq!(new.root.manifests, old.manifests, "nothing else changed");
    }

    /// The hosting side's bug (2026-12-16): a library route that rides a
    /// one-way road against its direction did not match back onto its
    /// own grid ("the roads of this world do not connect the track").
    /// Now `route-index` checks every route's round trip, and the GPX it
    /// wrote, matched back onto the grid read lean as the server reads it,
    /// gives the same edges (the same `edges_sha256` as the root lists).
    #[test]
    fn a_route_against_a_one_way_road_round_trips() {
        use ocw_world::manifest::{RootKeyPair, TrustStore};
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("v1");
        // "Lake Loop" rides the road from its first vertex to its last;
        // the road is one-way the other way round.
        grid_with(
            &dir,
            "Fictional Valley",
            766_000.0,
            ocw_world::graph::Oneway::Backward,
        );
        let out = tmp.path().join("routes");
        run(Args {
            worlds: Vec::new(),
            grids: vec![format!("{}/root.json", dir.display())],
            out: out.clone(),
            key: None,
        })
        .unwrap();
        let index =
            ocw_worldstore::route_library::read(&std::fs::read(out.join(ROUTES_FILE)).unwrap())
                .unwrap()
                .index;
        let text = std::fs::read_to_string(out.join(&index.routes[0].path)).unwrap();
        let gpx = ocw_world::gpx::Gpx::parse(&text).unwrap();
        let rk = RootKeyPair::from_seed("Route index test root", [81; 32]);
        let opts = ocw_worldstore::LoadOptions::new(
            TrustStore::new([rk.public()]),
            ocw_worldstore::WorldCache::new(tmp.path().join("cache")),
        );
        let g = ocw_worldstore::stream::file::grid_spec(&format!("{}/root.json", dir.display()))
            .unwrap();
        let (world, _lean) = ocw_worldstore::stream::lean::open_lean_grid(&g, &opts).unwrap();
        let pkg = &world.package;
        let net = ocw_world::RoadNetwork::new(pkg.graph.clone().unwrap());
        let m = ocw_world::matching::match_gpx(
            &net,
            &gpx,
            pkg.projection(),
            "Lake Loop",
            &ocw_world::matching::MatchParams::default(),
        )
        .unwrap();
        let back = ocw_world::GraphRoute::from_plan(&m.plan, &net);
        let (opened, _) =
            crate::grid_cmd::read_root(&dir, &ocw_world::manifest::TrustStore::default()).unwrap();
        assert_eq!(
            Some(ocw_world::grid::routes::edges_fingerprint(&back)),
            opened.root.zones[0].routes[0].edges_sha256,
            "{}",
            m.summary()
        );
        assert!(
            m.summary().contains("against a one-way road"),
            "{}",
            m.summary()
        );
    }
}
