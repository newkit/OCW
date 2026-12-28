//! The worlds a headless server can switch to (spec §3.2.1, World →
//! Change world in a shared session): its catalog is what
//! [`ocw_worldstore::discover`] finds – the cache and the packages next to
//! `--world` – and a [`crate::WorldSwitch`] names one of them by id,
//! `id@version`, name or file name. A client never makes the server load
//! a path of its choosing.

use std::sync::Arc;

use ocw_protocol::v1;
use ocw_world::RoadNetwork;
use ocw_worldstore::discover::WorldEntry;
use ocw_worldstore::{LoadOptions, load_world};

use crate::Course;

/// The catalog entry a request means: an exact id, `id@version` or spec
/// first, then the name or file name (ignoring case). Broken or blocked
/// packages are refused with their reason; parts of a world count too.
pub fn resolve<'a>(entries: &'a [WorldEntry], wanted: &str) -> Result<&'a WorldEntry, String> {
    let wanted = wanted.trim();
    let all: Vec<&WorldEntry> = entries.iter().flat_map(WorldEntry::members).collect();
    let stem = |e: &WorldEntry| {
        e.path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().to_lowercase())
    };
    let exact = all.iter().find(|e| {
        e.id == wanted || e.spec == wanted || format!("{}@{}", e.id, e.version) == wanted
    });
    let w = wanted.to_lowercase();
    let loose = || {
        all.iter().find(|e| {
            e.name.to_lowercase() == w
                || stem(e).as_deref() == Some(w.as_str())
                || stem(e).as_deref() == Some(w.trim_end_matches(".ocwpkg"))
        })
    };
    let Some(e) = exact.or_else(loose) else {
        let names: Vec<String> = all
            .iter()
            .filter(|e| e.is_rideable())
            .map(|e| format!("{} ({})", e.id, e.name))
            .collect();
        return Err(format!(
            "no world {wanted:?} (known: {})",
            if names.is_empty() {
                "none".into()
            } else {
                names.join(", ")
            }
        ));
    };
    match &e.blocked {
        Some(why) => Err(format!("{}: {why}", e.name)),
        None => Ok(e),
    }
}

/// The trees of every tile of `pkg` baked for the trunks off the road
/// ([`ocw_world::woods::bake_tile`]), on all cores.
pub fn bake_woods(pkg: &ocw_world::WorldPackage) -> ocw_world::woods::Woods {
    let keys: Vec<ocw_world::TileKey> = pkg.tiles.keys().copied().collect();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let chunk = keys.len().div_ceil(threads).max(1);
    let tiles = std::thread::scope(|s| {
        let parts: Vec<_> = keys
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    part.iter()
                        .filter_map(|k| Some((*k, ocw_world::woods::bake_tile(pkg, *k)?)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        parts
            .into_iter()
            .flat_map(|h| h.join().expect("baking the trees"))
            .collect()
    });
    ocw_world::woods::Woods::baked(pkg.tile_size_m, tiles)
}

/// The grid world's version for the protocol (spec 4.7.4 S-3c).
pub fn grid_id(g: &ocw_worldstore::stream::grid::GridWorldId) -> v1::WorldGridId {
    v1::WorldGridId {
        version: g.version.clone(),
        root_sha256: g.root_sha256.map(|s| s.0.to_vec()).unwrap_or_default(),
        zone: g.zone.clone(),
        blocks: g
            .blocks
            .iter()
            .map(|(name, sha)| v1::GridBlockRef {
                name: name.clone(),
                sha256: sha.0.to_vec(),
            })
            .collect(),
        earth: g.earth,
        start: g.start.map(|(lat, lon)| v1::EarthStart {
            lat_e6: (lat * 1e6).round() as i32,
            lon_e6: (lon * 1e6).round() as i32,
        }),
    }
}

/// Loads `spec` (verified, with its installed neighbours) and builds the
/// course: the route `route` of the package, else a free ride from a start
/// chosen by `seed`; with the [`v1::WorldChange`] that tells the clients.
pub fn load_course(
    spec: &str,
    route: Option<&str>,
    opts: &LoadOptions,
    neighbours: bool,
    seed: u64,
) -> Result<(Course, v1::WorldChange), String> {
    load_course_at(spec, route, opts, neighbours, seed).map(|(c, w, _)| (c, w))
}

/// [`load_course`] with the package's projection – its origin is where
/// the server fetches real weather (spec §14 Phase 9, S7); positions turn
/// into latitude / longitude with it (spec 4.7.3 KP).
pub fn load_course_at(
    spec: &str,
    route: Option<&str>,
    opts: &LoadOptions,
    neighbours: bool,
    seed: u64,
) -> Result<(Course, v1::WorldChange, ocw_world::geo::Projection), String> {
    let route = match route {
        Some(name) => CourseRoute::Package(name),
        None => CourseRoute::Free,
    };
    load_course_route(spec, route, opts, neighbours, seed)
}

/// What a loaded package is ridden on.
#[derive(Debug, Clone, Copy)]
pub enum CourseRoute<'a> {
    /// A free ride from the seeded start.
    Free,
    /// The package's route of this name.
    Package(&'a str),
    /// A route the host's app matched onto the package and sent as its
    /// edge list (spec 2.7 Q2 (a): a library route). The server only
    /// checks that it fits the package's road graph; it fetches nothing.
    Edges(&'a v1::RouteEdges),
}

/// [`load_course_at`] for any [`CourseRoute`]; a grid zone loaded lean
/// unless `OCW_GRID_FULL_LOAD=1` ([`grid_full_load`]).
pub fn load_course_route(
    spec: &str,
    route: CourseRoute<'_>,
    opts: &LoadOptions,
    neighbours: bool,
    seed: u64,
) -> Result<(Course, v1::WorldChange, ocw_world::geo::Projection), String> {
    load_course_as(spec, route, opts, neighbours, seed, !grid_full_load())
}

/// [`load_course_route`] with a grid zone loaded lean (`lean`, spec 4.7.4
/// *The server's lean world load*) or whole; a package is always loaded
/// whole.
pub fn load_course_as(
    spec: &str,
    route: CourseRoute<'_>,
    opts: &LoadOptions,
    neighbours: bool,
    seed: u64,
    lean: bool,
) -> Result<(Course, v1::WorldChange, ocw_world::geo::Projection), String> {
    load_course_from(spec, route, opts, neighbours, seed, lean, None)
}

/// Where a ride starts, known before its world is loaded (spec 4.7.5 E2
/// part 2): `--start X,Z` and a globe pick in the world's metres, a room's
/// `start` by latitude and longitude.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StartPlace {
    Local(f64, f64),
    LatLon(f64, f64),
}

impl StartPlace {
    /// The place in the world's metres (`projection`: the world's).
    pub fn local(&self, projection: &ocw_world::geo::Projection) -> (f64, f64) {
        match *self {
            Self::Local(x, z) => (x, z),
            Self::LatLon(lat, lon) => {
                let p = projection.project(lat, lon);
                (p[0], p[1])
            }
        }
    }

    fn lean_at(&self) -> ocw_worldstore::stream::grid::LeanAt {
        use ocw_worldstore::stream::grid::LeanAt;
        match *self {
            Self::Local(x, z) => LeanAt::Local([x, z]),
            Self::LatLon(lat, lon) => LeanAt::LatLon(lat, lon),
        }
    }
}

/// [`load_course_as`] with the free ride's start place `start`: a grid
/// zone loaded lean opens only the graph blocks around it (spec 4.7.5 E2
/// part 2) and the ride starts on the road nearest it ([`with_start`]). A
/// route ride starts at its route's start: its zone is opened whole first
/// (the route's roads are found by id in the whole graph until route text
/// v2 names their blocks), then the blocks no rider needs are dropped.
pub fn load_course_from(
    spec: &str,
    route: CourseRoute<'_>,
    opts: &LoadOptions,
    neighbours: bool,
    seed: u64,
    lean: bool,
    start: Option<StartPlace>,
) -> Result<(Course, v1::WorldChange, ocw_world::geo::Projection), String> {
    // An earth spec's start (`…/earth/root.json#LAT,LON`, spec 4.7.5 *E4d
    // – built*): the ride starts there unless a start is given.
    let start = start
        .or_else(|| spec_start(spec))
        .filter(|_| matches!(route, CourseRoute::Free));
    // A sent edge list's form first (nothing is loaded for a bad one).
    let sent = match route {
        CourseRoute::Edges(e) => Some((ocw_protocol::route_edges_from_wire(e)?, e)),
        _ => None,
    };
    // A route without a world (a room's GPX outside every world, spec
    // 2.2.1 *Off-road parts of a route*): ridden as a route file.
    let path = std::path::Path::new(spec);
    if is_route_file(path) {
        let (course, file) = route_file_course(path)?;
        let change = v1::WorldChange {
            name: file.name.clone(),
            route: file.name.clone(),
            ..Default::default()
        };
        return Ok((course, change, file.geo_projection()));
    }
    let fail = |e: ocw_worldstore::LoadError| match e {
        // A rider's own world whose key this server was not given (spec
        // §4.7 *User keys*): the operator decides, never a client.
        ocw_worldstore::LoadError::Verify(
            _,
            ocw_world::manifest::VerifyError::UntrustedKey(id),
        ) => {
            format!(
                "this server does not trust the user key that signed it (key {id}); its operator can trust it with `ocw-server --trust-key` (spec §4.7)"
            )
        }
        e => e.to_string(),
    };
    // A grid zone is loaded lean (spec 4.7.4 *The server's lean world
    // load*): its graph blocks now, the tiles around the riders as they
    // ride. A world package is loaded whole.
    let (world, lean) = match lean_grid_spec(spec, lean) {
        Some(g) => {
            let at = start.map(|s| s.lean_at());
            let (w, l) =
                ocw_worldstore::stream::lean::open_lean_grid_at(&g, opts, at).map_err(fail)?;
            tracing::info!(
                tiles = l.tile_count(),
                blocks = l.blocks().len(),
                "grid zone loaded lean: tiles read around the riders (spec 4.7.4){}",
                if l.wire_numbering().is_some() {
                    ", only the graph blocks around the start (spec 4.7.5 E2)"
                } else {
                    ""
                }
            );
            (w, Some(l))
        }
        None => (load_world(spec, opts).map_err(fail)?, None),
    };
    tracing::info!(world = %world.describe(), "world package");
    let hood = ocw_worldstore::neighbourhood(&world, spec, opts, neighbours);
    for line in &hood.log {
        tracing::info!("{line}");
    }
    let graph = hood
        .set
        .graph()
        .cloned()
        .ok_or("no road graph (rebuild it with world-builder package)")?;
    let net = Arc::new(match &lean {
        Some(l) => lean_network(graph, hood.set.name(), l),
        None => whole_network(graph, hood.set.name(), &world.package),
    });
    let change = v1::WorldChange {
        package_id: world.identity.id.clone(),
        version: world.identity.version,
        name: world
            .manifest
            .as_ref()
            .map_or_else(|| world.package.name.clone(), |m| m.name.clone()),
        world: Some(ocw_protocol::world_id(&net)),
        route: match route {
            CourseRoute::Free => String::new(),
            CourseRoute::Package(name) => name.to_owned(),
            CourseRoute::Edges(e) => e.name.clone(),
        },
        route_edges: sent.as_ref().map(|(_, e)| (*e).clone()),
        content_sha256: world.identity.content_hash.0.to_vec(),
        by: String::new(),
        grid: world.grid.as_ref().map(grid_id),
    };
    let pkg = &world.package;
    let origin = pkg.projection();
    let sent = sent.as_ref().map(|(r, _)| r);
    let course = course_on(pkg, net, route, sent, &change.name, seed)?;
    let course = match start {
        Some(s) => with_start(course, s.local(&origin))?,
        None => course,
    };
    bind_room(&course);
    prime_tiles(&course);
    Ok((course, change, origin))
}

/// The start an earth spec names (`#LAT,LON`, spec 4.7.5 *E4c – built*);
/// none for a zone (`#32N`) or no suffix.
pub fn spec_start(spec: &str) -> Option<StartPlace> {
    ocw_worldstore::stream::grid::split_suffix(spec)
        .2
        .map(|(lat, lon)| StartPlace::LatLon(lat, lon))
}

/// How far the course's riders may spread on a lean grid zone (spec 4.7.5
/// W5 (c)): a free ride 150 km around its start, a route ride its route's
/// corridor; the zone's block feed reads no block beyond it.
pub fn bind_room(course: &Course) {
    use ocw_world::grid::feed::RoomBound;
    let (net, bound) = match course {
        Course::Route(_) => return,
        Course::FreeRide { net, start } => {
            let p = net.geometry(start.edge).point_at(start.offset_m);
            (net, RoomBound::free_ride([p[0], p[2]]))
        }
        Course::RouteRide { net, plan } => (net, RoomBound::route(plan.points(net, 200.0))),
    };
    if let Some(feed) = net.tile_feed() {
        feed.set_room_bound(bound);
    }
}

/// What `route` rides on `net` (`sent`: the edge list sent for it, `name`
/// the world's name for messages).
fn course_on(
    pkg: &ocw_world::WorldPackage,
    net: Arc<RoadNetwork>,
    route: CourseRoute<'_>,
    sent: Option<&ocw_world::GraphRoute>,
    name: &str,
    seed: u64,
) -> Result<Course, String> {
    if let Some(sent) = sent {
        let plan = edges_plan(sent, &net, name)?;
        return Ok(Course::RouteRide {
            net,
            plan: Arc::new(plan),
        });
    }
    if let CourseRoute::Package(route) = route {
        let plan = route_plan(pkg, &net, route)?;
        return Ok(Course::RouteRide {
            net,
            plan: Arc::new(plan),
        });
    }
    free_ride_on(net, seed)
}

/// Whether the server loads grid zones whole (`OCW_GRID_FULL_LOAD=1`: for
/// comparisons and measurements; spec 4.7.4 *The server's lean world
/// load*) instead of lean.
pub fn grid_full_load() -> bool {
    std::env::var("OCW_GRID_FULL_LOAD").is_ok_and(|v| v == "1")
}

/// The grid zone `spec` names when it is to be loaded lean.
fn lean_grid_spec(spec: &str, lean: bool) -> Option<ocw_worldstore::stream::file::GridSpec> {
    ocw_worldstore::stream::file::grid_spec(spec).filter(|_| lean)
}

/// The tiles round the course's start read before anyone joins (a lean
/// world, spec 4.7.4): the session's first paths and the riders placed
/// at the start have them.
pub fn prime_tiles(course: &Course) {
    let (net, edge, offset_m) = match course {
        Course::Route(_) => return,
        Course::FreeRide { net, start } => (net, start.edge, start.offset_m),
        Course::RouteRide { net, plan } => {
            let (edge, offset_m, _) = plan.start();
            (net, edge, offset_m)
        }
    };
    if let Some(feed) = net.tile_feed() {
        let p = net.geometry(edge).point_at(offset_m);
        feed.around(&[[p[0], p[2]]]);
    }
}

/// The network of a lean grid zone (spec 4.7.4 *The server's lean world
/// load*): the base's junction surfaces and traffic rules, the per-tile
/// maps filled around the riders by `lean` (its tile feed).
fn lean_network(
    graph: ocw_world::graph::RoadGraph,
    name: String,
    lean: &Arc<ocw_worldstore::stream::lean::LeanGrid>,
) -> RoadNetwork {
    let p = lean.parts().clone();
    // The block feed drops blocks only from the zone's own graph (spec
    // 4.7.5 E2).
    lean.keep_blocks_if_ridden_on(&graph);
    let feed: Arc<dyn ocw_world::network::TileFeed> = lean.clone();
    let net = lean.with_base(|base| {
        RoadNetwork::new(graph)
            .with_package_name(name)
            // The stored junction surfaces (spec 4.8.10 W2), as drawn.
            .with_package_junctions(base)
            .with_obstacles(Some(p.obstacles))
            .with_road_feel(Some(p.road_feel))
            .with_leaves(Some(p.leaves))
            .with_ground(Some(p.ground))
            .with_woods(p.woods)
            .with_traffic_of(base)
    });
    // Opened around its start (spec 4.7.5 E2 part 2): a part of the
    // zone's graph, named on the wire as the zone's.
    let net = match lean.wire_numbering() {
        Some(w) => net.with_wire_numbering(Some(w)),
        None => net,
    };
    net.with_tile_feed(Some(feed))
}

/// The network of a world loaded whole (a package, or a grid zone with
/// `OCW_GRID_FULL_LOAD=1`): every map made from all its tiles now.
fn whole_network(
    graph: ocw_world::graph::RoadGraph,
    name: String,
    pkg: &ocw_world::WorldPackage,
) -> RoadNetwork {
    // The home package's obstacles (spec §14 Phase 12 K3; neighbours'
    // are not loaded on the server).
    let obstacles = ocw_world::obstacles::WorldObstacles::from_package(pkg).map(Arc::new);
    if let Some(o) = &obstacles {
        tracing::info!(
            tiles = o.tiles().count(),
            lamps = o.lamp_count(),
            mb = o.approx_bytes() as f64 / 1e6,
            "world obstacles (spec §14 Phase 12 K3)"
        );
    }
    // The damaged roads under the wheels (spec Phase 8 Q12).
    let road_feel = Arc::new(ocw_world::road_feel::RoadFeelMap::from_package(pkg));
    tracing::info!(
        strips = road_feel.strip_count(),
        "damaged road strips felt in the ride (spec Phase 8 Q12)"
    );
    let road_feel = Some(road_feel);
    // Where leaves lie on the roads (spec 4.6.2 Q6: wet leaves in the
    // ride), from the home package's land use.
    let leaves = ocw_world::leaves::LeafMap::from_package(pkg);
    tracing::info!(
        tiles = leaves.len(),
        mb = leaves.approx_bytes() as f64 / 1e6,
        "leaves on the roads (spec 4.6.2 Q6)"
    );
    // The ground away from the roads (spec §14 Phase 13A: riding off the
    // road after a unicorn landing), from the home package's tiles.
    let ground = ocw_world::ground::GroundMap::from_package(pkg);
    tracing::info!(
        tiles = ground.tile_count(),
        mb = ground.approx_bytes() as f64 / 1e6,
        "ground for riding off the road (spec §14 Phase 13A)"
    );
    // Off the road every drawn tree is an obstacle (spec 14 Phase 13 Q10
    // (a)): the trunks are made on demand near the riders there from the
    // home package's trees, baked per tile here (the trees' inputs would
    // be hundreds of MB).
    let woods =
        (ground.tile_count() > 0 && pkg.landuse.is_some()).then(|| Arc::new(bake_woods(pkg)));
    if let Some(w) = &woods {
        tracing::info!(
            tiles = pkg.tiles.len(),
            mb = w.baked_bytes() as f64 / 1e6,
            "trees off the road as trunks made on demand (spec 14 Phase 13 Q10)"
        );
    }
    RoadNetwork::new(graph)
        .with_package_name(name)
        // The junction surfaces the world builder stored (spec 4.8.10
        // W2): the server rides what the apps draw.
        .with_package_junctions(pkg)
        .with_obstacles(obstacles)
        .with_road_feel(road_feel)
        .with_leaves(Some(Arc::new(leaves)))
        .with_ground((ground.tile_count() > 0).then(|| Arc::new(ground)))
        .with_woods(woods)
        // The road traffic's rules (spec 18E T5): its `TRFC`.
        .with_traffic_of(pkg)
}

/// The route `name` on `net`: a route of the package by name, or a file –
/// an `ocw-graph-route` text or a GPX track matched onto the roads now,
/// its off-road parts kept (spec 2.2.1 *Off-road parts of a route*,
/// 6.2 *Rooms*: `--room ID=WORLD#FILE`). Off-road parts take the world's
/// terrain heights and land cover where it has them.
pub fn route_plan(
    pkg: &ocw_world::WorldPackage,
    net: &RoadNetwork,
    name: &str,
) -> Result<ocw_world::RoutePlan, String> {
    let file = std::path::Path::new(name);
    let plan = if file.is_file() {
        let text = std::fs::read_to_string(file).map_err(|e| format!("{name}: {e}"))?;
        let plan = route_plan_from_text(net, pkg.projection(), &text, file)?.with_ground(net);
        // Ridden as its text says, which is what the clients get
        // (`Welcome.graph_route_text`: two decimals).
        let text = ocw_world::GraphRoute::from_plan(&plan, net).to_text(None);
        return ocw_world::GraphRoute::parse(&text)
            .and_then(|(r, _)| r.resolve(net).map_err(|e| e.to_string()))
            .map_err(|e| format!("{name}: {e}"));
    } else {
        let stored = pkg.route(name).ok_or_else(|| {
            let names: Vec<&str> = pkg.routes.iter().map(|r| r.name.as_str()).collect();
            format!("no route {name:?} (the package has: {})", names.join(", "))
        })?;
        stored
            .resolve(net)
            .map_err(|e| format!("route {name:?} does not fit the road graph: {e}"))?
    };
    Ok(plan.with_ground(net))
}

/// A route file's text as a plan on `net`: `ocw-graph-route 1` or GPX.
fn route_plan_from_text(
    net: &RoadNetwork,
    proj: ocw_world::geo::Projection,
    text: &str,
    file: &std::path::Path,
) -> Result<ocw_world::RoutePlan, String> {
    let shown = file.display();
    if text.trim_start().starts_with("ocw-graph-route") {
        let (route, _) = ocw_world::GraphRoute::parse(text).map_err(|e| format!("{shown}: {e}"))?;
        return route
            .resolve(net)
            .map_err(|e| format!("{shown} does not fit the road graph: {e}"));
    }
    let gpx = ocw_world::gpx::Gpx::parse(text).map_err(|e| format!("{shown}: {e}"))?;
    let name = gpx.name.clone().unwrap_or_else(|| {
        file.file_stem()
            .map_or_else(|| "GPX route".into(), |s| s.to_string_lossy().into_owned())
    });
    let report = ocw_world::matching::match_gpx(
        net,
        &gpx,
        proj,
        &name,
        &ocw_world::matching::MatchParams::default(),
    )
    .map_err(|e| format!("{shown}: {e}"))?;
    tracing::info!(summary = %report.summary(), "GPX route matched");
    Ok(report.plan)
}

/// A route ridden without a world package (spec 2.2.1 *Off-road parts of
/// a route*: a GPX that lies outside every world): an `ocw-route 1` file
/// as it is, or a GPX track turned into one ([`ocw_world::RouteFile::from_gpx`]:
/// its own heights, no terrain). Its room rides it as [`Course::Route`].
pub fn route_file_course(path: &std::path::Path) -> Result<(Course, ocw_world::RouteFile), String> {
    let shown = path.display();
    let text = std::fs::read_to_string(path).map_err(|e| format!("{shown}: {e}"))?;
    let file = if text.trim_start().starts_with("ocw-route") {
        ocw_world::RouteFile::parse(&text).map_err(|e| format!("{shown}: {e}"))?
    } else {
        let gpx = ocw_world::gpx::Gpx::parse(&text).map_err(|e| format!("{shown}: {e}"))?;
        let name = gpx.name.clone().unwrap_or_else(|| {
            path.file_stem()
                .map_or_else(|| "GPX route".into(), |s| s.to_string_lossy().into_owned())
        });
        ocw_world::RouteFile::from_gpx(&gpx, &name).map_err(|e| format!("{shown}: {e}"))?
    };
    // Ridden as its text says, which is what the clients get
    // (`Welcome.route_file_text`).
    let file = ocw_world::RouteFile::parse(&file.to_text()).map_err(|e| format!("{shown}: {e}"))?;
    let route = file.to_route().map_err(|e| format!("{shown}: {e}"))?;
    Ok((Course::Route(route), file))
}

/// Whether `path` is a route to ride without a world: a GPX file or an
/// `ocw-route 1` file (not a package, not an `ocw-graph-route`).
pub fn is_route_file(path: &std::path::Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    if ext.as_deref() == Some("gpx") {
        return true;
    }
    if ext.as_deref() == Some("ocwpkg") {
        return false;
    }
    use std::io::Read;
    let mut head = [0u8; 16];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    head[..n].starts_with(b"ocw-route 1")
}

/// The plan of a route sent as an edge list (spec 2.7 Q2 (a)), checked
/// against the package's road graph `net` (`world`: its name, for the
/// message): every edge must be there and each step must start where the
/// last one ended.
pub fn edges_plan(
    route: &ocw_world::GraphRoute,
    net: &RoadNetwork,
    world: &str,
) -> Result<ocw_world::RoutePlan, String> {
    route.resolve(net).map_err(|e| {
        format!(
            "the route \"{}\" does not fit this server's package of {world}: {e} (the host's app and the server must have the same world version)",
            route.name
        )
    })
}

/// [`load_course_at`] riding a room's `route_text` (spec 6.2 *Rooms*): an
/// `ocw-graph-route 1` text made for this world (its package name and
/// graph fingerprint), refused otherwise
/// ([`crate::rooms::route_from_text`]).
pub fn load_course_text(
    spec: &str,
    route_text: &str,
    opts: &LoadOptions,
    neighbours: bool,
    seed: u64,
) -> Result<(Course, v1::WorldChange, ocw_world::geo::Projection), String> {
    let (course, mut change, origin) = load_course_at(spec, None, opts, neighbours, seed)?;
    let net = match course {
        Course::FreeRide { net, .. } | Course::RouteRide { net, .. } => net,
        Course::Route(_) => return Err("a route text needs a road graph".into()),
    };
    let plan = crate::rooms::route_from_text(route_text, &net)?;
    change.route = plan.name.clone();
    let course = Course::RouteRide {
        net,
        plan: Arc::new(plan),
    };
    bind_room(&course);
    Ok((course, change, origin))
}

/// A free ride on `net` from its seeded start: one start place for everyone
/// on the server (spec 6.1 *One start place*), a proper road, never a
/// service road or track.
pub fn free_ride_on(net: Arc<RoadNetwork>, seed: u64) -> Result<Course, String> {
    let (edge, offset_m, forward) = net.shared_start(seed).ok_or("empty road graph")?;
    Ok(Course::FreeRide {
        net,
        start: ocw_sim::FreeRideStart {
            edge,
            offset_m,
            forward,
        },
    })
}

/// Whether the file at `path` is the package with SHA-256 `content_sha256`
/// (the [`v1::WorldChange`]'s; read in pieces, never whole): a world
/// switch to the package the session rides already keeps its road
/// network instead of loading a second copy, which a 1 GB server cannot
/// hold beside the first (spec 11.5 *Memory*).
pub fn same_file(path: &std::path::Path, content_sha256: &[u8]) -> bool {
    use sha2::Digest as _;
    use std::io::Read as _;
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => h.update(&buf[..n]),
            Err(_) => return false,
        }
    }
    !content_sha256.is_empty() && h.finalize().as_slice() == content_sha256
}

/// The free ride's start moved to the road nearest the point `at` (local
/// metres of the package; `ocw-server --start X,Z`, spec 6.1 *One start
/// place*). A route ride starts at its route's start: an error.
pub fn with_start(course: Course, at: (f64, f64)) -> Result<Course, String> {
    match course {
        Course::FreeRide { net, .. } => {
            let (edge, offset_m, forward) = net
                .start_near([at.0, at.1])
                .ok_or("--start: the road graph is empty")?;
            let course = Course::FreeRide {
                net,
                start: ocw_sim::FreeRideStart {
                    edge,
                    offset_m,
                    forward,
                },
            };
            bind_room(&course);
            Ok(course)
        }
        _ => Err("--start needs a free ride (a route starts at its own start)".into()),
    }
}

/// Where a free ride starts, as a log line: the road, its class, the point.
pub fn start_line(course: &Course) -> Option<String> {
    let Course::FreeRide { net, start } = course else {
        return None;
    };
    let e = net.edge(start.edge);
    let p = net.geometry(start.edge).point_at(start.offset_m);
    Some(format!(
        "{} ({:?}) at x={:.0} z={:.0}",
        e.name.as_deref().unwrap_or("unnamed road"),
        e.class,
        p[0],
        p[2]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_worldstore::discover::{Source, Status};

    fn entry(id: &str, name: &str, file: &str, blocked: Option<&str>) -> WorldEntry {
        WorldEntry {
            spec: format!("/srv/{file}"),
            id: id.into(),
            version: 3,
            name: name.into(),
            path: Some(format!("/srv/{file}").into()),
            source: Source::Folder,
            size_bytes: 1,
            created_unix_s: None,
            status: blocked.map_or(Status::Unsigned, |b| Status::Broken(b.into())),
            blocked: blocked.map(Into::into),
            summary: None,
            attributions: Vec::new(),
            parts: Vec::new(),
            also: Vec::new(),
        }
    }

    /// A package with a road graph (one straight edge, one tile).
    fn graph_package(name: &str) -> Vec<u8> {
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
        use ocw_world::package::{Tile, TileKey};
        let key = TileKey { x: 0, z: 0 };
        ocw_world::WorldPackage {
            name: name.into(),
            origin: (47.14, 9.52),
            tile_size_m: 1000.0,
            samples: 2,
            tiles: [(
                key,
                Tile {
                    key,
                    heights: vec![450.0; 4],
                    roads: Vec::new(),
                },
            )]
            .into(),
            graph: Some(
                RoadGraph {
                    vertices: vec![[100.0, 500.0], [900.0, 500.0]],
                    edges: vec![Edge {
                        id: EdgeId(7),
                        from: VertexId(0),
                        to: VertexId(1),
                        points: vec![[100.0, 500.0], [900.0, 500.0]],
                        class: RoadClass::Secondary,
                        name: None,
                        width_m: 6.0,
                        bridge: false,
                        tunnel: false,
                        dead_end_m: None,
                        boundary: false,
                        oneway: Oneway::No,
                        bike: Default::default(),
                        osm_way: 1,
                        profile: Vec::new(),
                    }],
                    boundary_vertices: Default::default(),
                }
                .into(),
            ),
            routes: Vec::new(),
            region: None,
            time_zone: None,
            landuse: None,
            buildings: None,
            bridges: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        }
        .to_bytes()
    }

    /// The host asks for a rider's own world (spec §4.7 *User keys*): the
    /// server loads it only when its operator trusts the key – a client
    /// never makes it trust one.
    #[test]
    fn a_user_signed_world_needs_the_servers_own_trust() {
        use ocw_world::manifest::{
            Attribution, Manifest, RootKeyPair, SignedManifest, SigningKeyPair, TrustStore,
        };
        let now = 1_800_000_000;
        let root = RootKeyPair::from_seed("Ada Rider", [121; 32]);
        let cert = root.certify(
            "Ada Rider",
            SigningKeyPair::public_key_of([122; 32]),
            now - 10,
            now + 1000,
        );
        let key = SigningKeyPair::new([122; 32], cert)
            .unwrap()
            .with_root(root.public())
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let bytes = graph_package("Ada's Strip");
        let mut m = Manifest::new(
            "user/ada/strip",
            "Ada's Strip",
            1,
            now,
            "test",
            vec![Attribution::openstreetmap()],
        )
        .unwrap();
        m.add_file("strip.ocwpkg", &bytes).unwrap();
        let p = dir.path().join("strip.ocwpkg");
        std::fs::write(&p, &bytes).unwrap();
        std::fs::write(
            dir.path().join("strip.ocwpkg.manifest.json"),
            SignedManifest::signed(&m, &key).to_json(),
        )
        .unwrap();
        let opts = LoadOptions {
            now_unix_s: now,
            // Not even with --allow-unsigned.
            allow_unsigned: true,
            ..LoadOptions::new(
                TrustStore::default(),
                ocw_worldstore::WorldCache::new(dir.path().join("cache")),
            )
        };
        let spec = p.to_str().unwrap();
        let e = load_course(spec, None, &opts, false, 1).err().unwrap();
        assert!(
            e.contains("does not trust") && e.contains("--trust-key"),
            "{e}"
        );
        let trusting = LoadOptions {
            trust: ocw_worldstore::userkeys::with_user_keys(
                TrustStore::default(),
                &[root.public()],
            ),
            ..opts
        };
        let (_, change) = load_course(spec, None, &trusting, false, 1).unwrap();
        assert_eq!(
            (change.package_id.as_str(), change.version),
            ("user/ada/strip", 1)
        );
    }

    #[test]
    fn requests_name_a_world_of_the_catalog() {
        let mut li = entry(
            "europe/liechtenstein",
            "Liechtenstein",
            "liechtenstein.ocwpkg",
            None,
        );
        li.parts.push(entry(
            "europe/graubuenden",
            "Graubuenden",
            "gr.ocwpkg",
            None,
        ));
        let entries = vec![
            li,
            entry(
                "europe/blackforest",
                "Black Forest",
                "blackforest.ocwpkg",
                None,
            ),
            entry(
                "local/zip",
                "zip",
                "zip.ocwpkg",
                Some("not an OCW world package"),
            ),
        ];
        let id = |w: &str| resolve(&entries, w).map(|e| e.id.clone());
        assert_eq!(id("europe/blackforest").unwrap(), "europe/blackforest");
        assert_eq!(id("europe/blackforest@3").unwrap(), "europe/blackforest");
        assert_eq!(id("black forest").unwrap(), "europe/blackforest");
        assert_eq!(id("blackforest.ocwpkg").unwrap(), "europe/blackforest");
        assert_eq!(id(" Liechtenstein ").unwrap(), "europe/liechtenstein");
        assert_eq!(id("graubuenden").unwrap(), "europe/graubuenden", "a part");
        let err = id("zip").unwrap_err();
        assert!(err.contains("not an OCW world package"), "{err}");
        // Paths the client names are not loaded unless listed.
        let err = id("/etc/passwd").unwrap_err();
        assert!(
            err.contains("no world \"/etc/passwd\"") && err.contains("europe/blackforest"),
            "{err}"
        );
    }

    /// A switch to the world the session rides already keeps its road
    /// network (spec 11.5 *Memory*: a second copy of Liechtenstein beside
    /// the first ran a 1 GB server out of memory): the file is
    /// recognised by its bytes, any other file or a changed one is loaded.
    #[test]
    fn a_switch_to_the_same_package_keeps_its_road_network() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("strip.ocwpkg");
        std::fs::write(&p, graph_package("Strip")).unwrap();
        let opts = LoadOptions {
            allow_unsigned: true,
            ..LoadOptions::new(
                ocw_world::manifest::TrustStore::default(),
                ocw_worldstore::WorldCache::new(dir.path().join("cache")),
            )
        };
        let spec = p.to_string_lossy().into_owned();
        let (course, change, _) = load_course_at(&spec, None, &opts, false, 1).unwrap();
        assert!(same_file(&p, &change.content_sha256));
        // Missing, other bytes, no hash: not the same.
        assert!(!same_file(
            &dir.path().join("none.ocwpkg"),
            &change.content_sha256
        ));
        assert!(!same_file(&p, &[]));
        let other = dir.path().join("other.ocwpkg");
        std::fs::write(&other, graph_package("Other")).unwrap();
        assert!(!same_file(&other, &change.content_sha256));
        // The new free ride runs on the very same network.
        let Course::FreeRide { net, .. } = &course else {
            panic!("a free ride");
        };
        let Course::FreeRide { net: again, .. } = free_ride_on(net.clone(), 1).unwrap() else {
            panic!("a free ride");
        };
        assert!(Arc::ptr_eq(net, &again));
    }
}
