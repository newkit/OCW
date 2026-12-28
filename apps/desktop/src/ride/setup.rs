//! Building a ride from its options (spec §3.2.1, M3): the route, the
//! terrain around a route file, the world package with its installed
//! neighbours and road network, the free-ride start or the route on the
//! road graph. The same code runs at program start (main thread, errors
//! end the program) and for an in-app switch (`ride.switch`, on a
//! background thread; errors keep the current ride). No Bevy world is
//! touched here: the result is plain data that `ride::apply` inserts.

use ocw_worldstore::world_list::{NO_ROAD_NEAR, START_REACH_M};
use std::sync::Arc;

use ocw_world::{ElevationGrid, RoadNetwork, Route};

use super::choice::RideChoice;
use crate::Args;
use crate::connection::FreeRideSetup;
use crate::worlds::{self, WorldInfo};

/// Everything a new ride session needs, loaded.
pub struct RideSetup {
    pub choice: RideChoice,
    /// The route (in free ride: a placeholder, riders ride their paths).
    pub route: Route,
    /// Real terrain around a route file.
    pub terrain_base: Option<ElevationGrid>,
    /// Free ride or a route on the road graph.
    pub free: Option<FreeRideSetup>,
    pub world: Option<WorldSetup>,
    /// The tiles round the start, built while it loaded ([`super::tiles`]).
    pub tiles: Option<ocw_render::tiles_ahead::TilesAhead>,
}

/// The world package of a ride.
pub struct WorldSetup {
    pub info: WorldInfo,
    pub render: ocw_render::package::PackageWorld,
    /// The road network of the package and its neighbours (packages with a
    /// road graph only): free ride, routes, GPX import.
    pub net: Option<Arc<RoadNetwork>>,
    /// The package's routes (section `ROUT`): name, length and climbing.
    pub routes: Vec<super::world::RouteInfo>,
    /// What World → About this world shows.
    pub details: super::world::WorldDetails,
    /// The projection of the package's local metres (spec 4.7.3 KP).
    pub projection: ocw_world::geo::Projection,
    /// The home package streamed from its file (spec 4.7.4 S-1; `None`
    /// with `--whole-world` or a route file).
    pub stream: Option<crate::world_stream::DesktopStream>,
}

/// A built-in test route by name.
pub fn test_route(name: &str) -> Option<Route> {
    match name {
        "hills" => Some(Route::test_hills()),
        "loop" => Some(Route::test_loop()),
        _ => None,
    }
}

/// Loads the ride `args` describes.
pub fn build(args: &Args) -> Result<RideSetup, String> {
    let choice = RideChoice::from_args(args);
    // A place without a ride named: a free ride there, so its roads are
    // read around that place too (`world_stream::lean_start`).
    let there;
    let args = if args.place_alone() {
        let mut a = args.clone();
        a.free_ride = true;
        there = a;
        &there
    } else {
        args
    };
    let from_there;
    let args = match crate::world_stream::spec_at_start(args) {
        Some(world) => {
            let mut a = args.clone();
            a.world = Some(world);
            from_there = a;
            &from_there
        }
        None => args,
    };
    let (route, terrain_base) = match &args.route_file {
        Some(path) => load_route_file(path)?,
        None => match test_route(args.route_name()) {
            Some(r) => (r, None),
            None if args.world.is_some() => (Route::test_hills(), None),
            None => {
                return Err(format!(
                    "--route {}: not a test route (hills, loop); package routes need --world",
                    args.route_name()
                ));
            }
        },
    };
    let mut setup = RideSetup {
        choice,
        route,
        terrain_base,
        free: None,
        world: None,
        tiles: None,
    };
    let Some(spec) = &args.world else {
        return Ok(setup);
    };
    // The home package streamed from its file (spec 4.7.4 S-1): its base
    // and coarse far level now, its tiles around the rider; a route file
    // is fitted to the whole package's roads, so it loads it whole.
    // A free ride from a start place on a grid zone (spec 4.7.5 E2 part
    // 2): only the graph blocks around the start, the rest as the rider
    // nears them (the lean ride's blocks, off the frame).
    let mut lean = None;
    let mut opened = if args.whole_world || args.route_file.is_some() {
        None
    } else if let Some(at) = crate::world_stream::lean_start(args, spec) {
        let (o, ride) = crate::world_stream::open_lean(args, spec, at)?;
        lean = Some(ride);
        Some(o)
    } else {
        Some(crate::world_stream::open(args, spec)?)
    };
    let loaded = match &opened {
        Some(o) => o.world.clone(),
        None => worlds::try_load(args, spec)?,
    };
    // A lean ride's graph keeps its slots: no neighbour is joined into it.
    let lean_alone;
    let hood_args = if lean.is_some() {
        let mut a = args.clone();
        a.no_neighbours = true;
        lean_alone = a;
        &lean_alone
    } else {
        args
    };
    let mut hood = worlds::try_neighbourhood(hood_args, spec, &loaded)?;
    let info = WorldInfo::of(spec, &loaded, &hood);
    let details = super::world::WorldDetails::of(&loaded, &hood.worlds);
    let pkg = &loaded.package;
    // A remote server rides the route file as it is (it has no package
    // for a route file): only the local server's route is fitted.
    if let (Some(path), None) = (&args.route_file, &args.server) {
        setup.route = route_file_on_package(path, pkg)?;
    }
    let mut parts = match &opened {
        Some(o) => streamed_parts(o, &hood),
        None => whole_parts(pkg, &hood),
    };
    // The lean ride's network (named on the wire as the zone's graph by
    // the base's junction records): its feed hands the app's own server
    // every new network (spec 4.7.5 E2 part 2).
    if let Some(ride) = &lean
        && let Some(net) = parts.net.take()
    {
        let feed: Arc<dyn ocw_world::network::TileFeed> = ride.feed();
        let n = Arc::unwrap_or_clone(net).with_tile_feed(Some(feed));
        parts.net = Some(Arc::new(n));
    }
    let net = parts.net.clone();
    // `--world` alone: the package's first route, else a free ride.
    let world_alone = args.world_alone();
    let alone;
    let args = if world_alone {
        // On a remote server: a free ride, as `ocw-server --world` alone.
        let first = match &args.server {
            Some(_) => None,
            None => pkg.routes.first().map(|r| r.name.as_str()),
        };
        let (resolved, note) = world_alone_ride(args, first, net.is_some());
        println!("{note}");
        alone = resolved;
        &alone
    } else {
        args
    };
    setup.choice = RideChoice::from_args(args);
    if args.free_ride || args.graph_route() {
        let Some(net) = &net else {
            return Err(format!(
                "{spec}: no road graph in this world package; rebuild it with `world-builder package` (format OCWPKG02)"
            ));
        };
        let free = match free_ride_setup(args, pkg, net.clone()) {
            // The package's own first route does not fit its graph: a free
            // ride rather than no ride.
            Err(e) if world_alone && args.route.is_some() => {
                eprintln!("{e}; free ride instead");
                let mut fallback = args.clone();
                fallback.route = None;
                fallback.free_ride = true;
                setup.choice = RideChoice::from_args(&fallback);
                free_ride_setup(&fallback, pkg, net.clone())?
            }
            other => other?,
        };
        setup.free = Some(free);
    }
    let routes = pkg
        .routes
        .iter()
        .map(|r| {
            let plan = net.as_ref().and_then(|n| r.resolve(n).ok().map(|p| (p, n)));
            super::world::RouteInfo {
                name: r.name.clone(),
                length_m: plan
                    .as_ref()
                    .map_or_else(|| graph_route_length_m(r), |(p, _)| p.length_m()),
                climb_m: plan.map(|(p, n)| p.elevation_gain_m(n)),
            }
        })
        .collect();
    let projection = pkg.projection();
    // The streamed home package's first tiles: the start's surroundings
    // and the first 5 km of the road ahead (4.7.4 Q6).
    let stream = match opened.as_mut() {
        Some(o) => {
            let start = match &setup.free {
                Some(f) => {
                    let p = f.net.geometry(f.start.edge).point_at(f.start.offset_m);
                    [p[0], p[2]]
                }
                None => {
                    let p = setup.route.sample(0.0).position;
                    [p[0], p[2]]
                }
            };
            let ahead = crate::world_stream::start_ahead(setup.free.as_ref());
            let mut parts = parts;
            parts.route_points =
                crate::world_stream::route_points(setup.free.as_ref(), &setup.route);
            let (mut stream, first) = crate::world_stream::start(o, start, &ahead, parts)?;
            stream.lean = lean.take();
            // A route's off-road parts take the terrain's heights and cover
            // now that their tiles are in (spec 2.7: they streamed in with
            // the road ahead; before, only the GPX heights were known).
            if let Some(f) = setup.free.as_mut()
                && let Some(plan) = f.plan.take()
            {
                f.plan = Some(if plan.tracks.is_empty() {
                    plan
                } else {
                    Arc::new((*plan).clone().with_ground(&f.net))
                });
            }
            let set = &mut hood.set;
            set.set_streamed(0, Some(first));
            set.set_far(0, o.far.take().map(Arc::new));
            set.set_tile_keys(0, stream.resident.all_keys().collect::<Vec<_>>());
            // The neighbours stream the same way when the rider comes near
            // (the renderer's loader of whole packages is not used).
            let mut stream = stream.with_neighbours(crate::world_stream::NeighbourSpecs {
                specs: hood.specs.clone(),
                identities: hood.identities.clone(),
                opts: worlds::load_options(args)?,
            });
            // A start on a neighbour's road: its tiles before the ride too.
            stream.prime_neighbours(&mut hood.set, start)?;
            Some(stream)
        }
        None => None,
    };
    let render = match &stream {
        Some(_) => ocw_render::package::PackageWorld {
            set: Arc::new(hood.set),
            loader: None,
        },
        None => worlds::package_world(args, hood),
    };
    setup.world = Some(WorldSetup {
        info,
        render,
        net,
        routes,
        details,
        projection,
        stream,
    });
    Ok(setup)
}

/// The ride's parts of a whole package: obstacles, road feel, ground,
/// trees and the road network with its neighbours.
fn whole_parts(
    pkg: &ocw_world::WorldPackage,
    hood: &ocw_worldstore::Neighbourhood,
) -> crate::world_stream::RideParts {
    // The home package's static obstacles (spec §14 Phase 12 K3).
    let obstacles = ocw_world::obstacles::WorldObstacles::from_package(pkg).map(Arc::new);
    // The damaged roads under the wheels (spec Phase 8 Q12).
    let road_feel = Some(Arc::new(ocw_world::road_feel::RoadFeelMap::from_package(
        pkg,
    )));
    let ground = Some(Arc::new(ocw_world::ground::GroundMap::from_package(pkg)))
        .filter(|g| g.tile_count() > 0);
    // Off the road every drawn tree is an obstacle (spec 14 Phase 13 Q10
    // (a)): the trunks are made on demand from the package the renderer
    // draws (the same `Arc`, no copy).
    let woods = ground
        .as_ref()
        .and(hood.set.home().package())
        .filter(|p| p.landuse.is_some())
        .map(|p| Arc::new(ocw_world::woods::Woods::new(p.clone())));
    // The joined graph shared, not copied (172 MB on the Black Forest
    // north grid, 2026-12-15).
    let net = hood.set.graph_arc().cloned().map(|graph| {
        Arc::new(
            RoadNetwork::new(graph)
                .with_package_name(hood.set.name())
                // The stored junction surfaces (spec 4.8.10 W2), as drawn.
                .with_package_junctions(pkg)
                .with_obstacles(obstacles.clone())
                .with_road_feel(road_feel.clone())
                // Wet leaves in the ride (spec 4.6.2 Q6).
                .with_leaves(Some(Arc::new(ocw_world::leaves::LeafMap::from_package(
                    pkg,
                ))))
                // Riding off the road after a unicorn landing (spec §14
                // Phase 13A): the home package's ground.
                .with_ground(ground.clone())
                .with_woods(woods.clone())
                // The road traffic's rules (spec 18E T5): its `TRFC`.
                .with_traffic_of(pkg),
        )
    });
    crate::world_stream::RideParts {
        route_points: Vec::new(),
        net,
        road_feel,
        ground,
        obstacles,
        woods,
    }
}

/// The streamed ride's static obstacles: from the base (`OBST`, buildings,
/// railings, tunnel walls) – or, for a grid zone whose tiles carry their
/// details (spec 4.7.4 Q11 (a)), from the tiles as they come
/// (`ocw_ui::world_stream::detail_tiles`); the street lamps' poles always
/// come with the tiles.
pub(crate) fn streamed_obstacles(
    o: &ocw_worldstore::stream::file::OpenedPackage,
) -> Arc<ocw_world::obstacles::WorldObstacles> {
    Arc::new(
        ocw_world::obstacles::WorldObstacles::from_streamed_base(o.base.package.base())
            .with_streamed_details(o.base.package.carries_tile_details()),
    )
}

/// The ride's parts of a streamed package (spec 4.7.4 S-1, as the
/// browser's): from its base, the tiles' parts added as they stream in.
fn streamed_parts(
    o: &ocw_worldstore::stream::file::OpenedPackage,
    hood: &ocw_worldstore::Neighbourhood,
) -> crate::world_stream::RideParts {
    let base = o.base.package.base();
    let details = o.base.package.carries_tile_details();
    let obstacles = Some(streamed_obstacles(o));
    let road_feel = Some(Arc::new(ocw_world::road_feel::RoadFeelMap::from_package(
        base,
    )));
    let ground = Some(Arc::new(ocw_world::ground::GroundMap::from_package(base)));
    let woods = (o.base.package.land_use().is_some() || details)
        .then(|| Arc::new(ocw_world::woods::Woods::empty(base.tile_size_m)));
    let leaves = ocw_world::leaves::LeafMap::from_streamed(base, o.base.package.land_use())
        .with_streamed_tiles(details);
    // The joined graph shared, not copied (172 MB on the Black Forest
    // north grid, 2026-12-15).
    let net = hood.set.graph_arc().cloned().map(|graph| {
        Arc::new(
            RoadNetwork::new(graph)
                .with_package_name(hood.set.name())
                // The stored junction surfaces (spec 4.8.10 W2): `JNCT`
                // comes with the streamed base.
                .with_package_junctions(base)
                .with_obstacles(obstacles.clone())
                .with_road_feel(road_feel.clone())
                .with_leaves(Some(Arc::new(leaves)))
                .with_ground(ground.clone())
                .with_woods(woods.clone())
                .with_traffic_of(base),
        )
    });
    crate::world_stream::RideParts {
        route_points: Vec::new(),
        net,
        road_feel,
        ground,
        obstacles,
        woods,
    }
}

/// What `--world` without a route option rides ([`Args::world_alone`]):
/// the package's first route (section `ROUT`), else a free ride; a
/// package without a road graph keeps the default test route. The ride
/// options for it and a line for the log.
pub fn world_alone_ride(args: &Args, first_route: Option<&str>, has_graph: bool) -> (Args, String) {
    let mut a = args.clone();
    let note = match (has_graph, first_route) {
        (false, _) => format!(
            "--world without a route option: the package has no road graph, riding the test route {}",
            args.route_name()
        ),
        (true, Some(name)) => {
            a.route = Some(name.to_string());
            format!(
                "--world without a route option: riding the package's first route {name:?} (--free-ride for a free ride)"
            )
        }
        (true, None) => {
            a.free_ride = true;
            "--world without a route option: the package has no routes, free ride".to_string()
        }
    };
    (a, note)
}

/// The length of a stored route (sum of its edge steps).
pub fn graph_route_length_m(r: &ocw_world::GraphRoute) -> f64 {
    r.steps
        .iter()
        .map(|s| match s {
            ocw_world::RouteStep::Edge { from_m, to_m, .. } => (to_m - from_m).abs(),
            ocw_world::RouteStep::Turnaround => 0.0,
            ocw_world::RouteStep::Track(t) => t.length_m(),
        })
        .sum()
}

/// Free ride: where to start on the road network (joined with the
/// neighbours, spec §2.2.2), or the route to follow on it.
/// Where a free ride starts in the world's metres: `--start X,Z`,
/// `--start-at LAT,LON`, or the place an earth's spec names (`#LAT,LON`).
fn start_place(args: &Args, pkg: &ocw_world::WorldPackage) -> Option<[f64; 2]> {
    let named = || {
        let spec = args.world.as_deref()?;
        ocw_worldstore::stream::grid::source_of(spec)?.start
    };
    args.start.map(|(x, z)| [x, z]).or_else(|| {
        let (lat, lon) = args.start_at.or_else(named)?;
        Some(pkg.projection().project(lat, lon))
    })
}

fn free_ride_setup(
    args: &Args,
    pkg: &ocw_world::WorldPackage,
    net: Arc<RoadNetwork>,
) -> Result<FreeRideSetup, String> {
    // A ride with a server whose route is not one of this package (an
    // older server riding a hosted ride's uploaded GPX without sending its
    // text): the server's course comes with its Welcome – a free ride
    // here until then, never a failed load.
    let missing_server_route = args.server.is_some()
        && args.graph_route()
        && args.route_gpx.is_none()
        && !std::path::Path::new(args.route_name()).is_file()
        && pkg.route(args.route_name()).is_none();
    if missing_server_route {
        tracing::warn!(
            "the server's route {:?} is not a route of {}: riding the server's course from its Welcome",
            args.route_name(),
            pkg.name
        );
    }
    if args.graph_route() && !missing_server_route {
        let plan = graph_route_plan(args, pkg, &net)?;
        println!(
            "route {}: {:.1} km, {} steps{}",
            plan.name,
            plan.length_m() / 1000.0,
            plan.steps.len(),
            if plan.is_loop { ", a loop" } else { "" }
        );
        let (edge, offset_m, forward) = plan.start();
        return Ok(FreeRideSetup {
            projection: pkg.projection(),
            net,
            start: ocw_sim::FreeRideStart {
                edge,
                offset_m,
                forward,
            },
            plan: Some(Arc::new(plan)),
        });
    }
    let place = start_place(args, pkg);
    // A start picked in the app or named in degrees is where the ride
    // starts, or it does not load: never a road far away. (`--start X,Z` on
    // the command line takes the nearest road; a server says its own.)
    let named = args.start.is_none() && args.server.is_none();
    if let Some(p) = place.filter(|_| args.start_picked || named)
        && net.nearest_within(p, START_REACH_M).is_none()
    {
        return Err(NO_ROAD_NEAR.into());
    }
    let start = match place {
        Some(p) => net.start_near(p),
        None => {
            let random = args
                .random_start
                .unwrap_or(args.screenshot.is_none() && args.capture.is_none());
            let seed = if random {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos() as u64)
            } else {
                1
            };
            net.random_start(seed)
        }
    };
    let (edge, offset_m, forward) = start.ok_or("the road graph is empty")?;
    let e = net.edge(edge);
    println!(
        "free ride from {} ({:?}), {:.0} m along edge {}",
        e.name.as_deref().unwrap_or("unnamed road"),
        e.class,
        offset_m,
        e.id.0
    );
    Ok(FreeRideSetup {
        projection: pkg.projection(),
        net,
        start: ocw_sim::FreeRideStart {
            edge,
            offset_m,
            forward,
        },
        plan: None,
    })
}

/// Matches a GPX file onto `net` (spec §2.7): the plan and the report.
pub fn match_gpx_file(
    path: &std::path::Path,
    net: &RoadNetwork,
    projection: ocw_world::geo::Projection,
    params: &ocw_world::matching::MatchParams,
) -> Result<ocw_world::matching::MatchReport, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let gpx = ocw_world::gpx::Gpx::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let name = gpx.name.clone().unwrap_or_else(|| {
        path.file_stem()
            .map_or("GPX route".into(), |s| s.to_string_lossy().into_owned())
    });
    ocw_world::matching::match_gpx(net, &gpx, projection, &name, params)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The route to ride on the road graph: a GPX file matched now, an
/// `ocw-graph-route` file, or a route of the package by name.
fn graph_route_plan(
    args: &Args,
    pkg: &ocw_world::WorldPackage,
    net: &RoadNetwork,
) -> Result<ocw_world::RoutePlan, String> {
    if let Some(path) = &args.route_gpx {
        let report = match_gpx_file(
            path,
            net,
            pkg.projection(),
            &ocw_world::matching::MatchParams::default(),
        )?;
        println!("{}", report.summary());
        // Off-road parts ride the world's terrain (spec 2.2.1, M7).
        return Ok(report.plan.with_ground(net));
    }
    let file = std::path::Path::new(args.route_name());
    if file.is_file() {
        return read_graph_route(file, net, &pkg.name);
    }
    let route = pkg.route(args.route_name()).ok_or_else(|| {
        let names: Vec<&str> = pkg.routes.iter().map(|r| r.name.as_str()).collect();
        format!(
            "no route {:?} in {} (it has: {}); add one with `world-builder gpx`",
            args.route_name(),
            pkg.name,
            if names.is_empty() {
                "none".to_string()
            } else {
                names.join(", ")
            }
        )
    })?;
    route
        .resolve(net)
        .map_err(|e| format!("route {:?} does not fit the road graph: {e}", route.name))
}

/// An `ocw-graph-route` file resolved on `net` (package `pkg_name`).
pub fn read_graph_route(
    file: &std::path::Path,
    net: &RoadNetwork,
    pkg_name: &str,
) -> Result<ocw_world::RoutePlan, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let (route, package) =
        ocw_world::GraphRoute::parse(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    if let Some((name, hash)) = package
        && hash != net.fingerprint()
    {
        eprintln!(
            "{}: made for {name} ({hash:016x}), this package is {pkg_name} ({:016x}); trying the stable edge IDs",
            file.display(),
            net.fingerprint()
        );
    }
    route.resolve(net).map_err(|e| {
        format!(
            "{}: the route does not fit this package's road graph: {e} (re-match it with world-builder gpx)",
            file.display()
        )
    })
}

fn read_route_file(path: &std::path::Path) -> Result<ocw_world::RouteFile, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    ocw_world::RouteFile::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Loads an ocw-route file: the route and the terrain around it.
pub fn load_route_file(path: &std::path::Path) -> Result<(Route, Option<ElevationGrid>), String> {
    let file = read_route_file(path)?;
    let route = file
        .to_route()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((route, file.grid))
}

/// A route file ridden in a world package: its heights fitted onto the
/// package's road surface where they differ (a route file and a package
/// built from different terrain models, `ocw_world::route_fit`), so the
/// rider rides on the drawn road and tunnels are found where they are.
pub fn route_file_on_package(
    path: &std::path::Path,
    pkg: &ocw_world::WorldPackage,
) -> Result<Route, String> {
    let mut file = read_route_file(path)?;
    let fit = ocw_world::route_fit::fit_heights(&mut file.points, |x, z, d| {
        pkg.road_heights_along(x, z, d)
    });
    if fit.fitted {
        eprintln!(
            "warning: {}: the route is up to {:.1} m off the roads of the world package (mean {:+.1} m over {} points; built from different terrain?): its heights follow the package's roads",
            path.display(),
            fit.worst_m,
            fit.mean_m,
            fit.on_roads
        );
    }
    file.to_route()
        .map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::super::choice::WorldMode;
    use super::*;
    use clap::Parser;

    fn args(v: &[&str]) -> Args {
        Args::parse_from(std::iter::once("ocw-desktop").chain(v.iter().copied()))
    }

    #[test]
    fn test_routes_need_no_files() {
        let s = build(&args(&["--route", "loop"])).unwrap();
        assert_eq!(s.choice, RideChoice::TestRoute("loop".into()));
        assert_eq!(s.route.name(), Route::test_loop().name());
        assert!(s.free.is_none() && s.world.is_none() && s.terrain_base.is_none());
    }

    #[test]
    fn bad_rides_are_errors_not_exits() {
        assert!(
            build(&args(&["--route", "Valley"]))
                .err()
                .unwrap()
                .contains("not a test route")
        );
        let missing = std::env::temp_dir().join("ocw-no-such-file.route");
        assert!(build(&args(&["--route-file", missing.to_str().unwrap()])).is_err());
        let missing = std::env::temp_dir().join("ocw-no-such-world.ocwpkg");
        assert!(
            build(&args(&[
                "--world",
                missing.to_str().unwrap(),
                "--free-ride"
            ]))
            .is_err()
        );
    }

    /// The browser's links of 2026-12-28 (spec 3.2.1 *A place alone is a
    /// free ride there*): `--world` with a place and nothing to ride there – the
    /// earth's `#LAT,LON`, `--start-at`, `--start` – is a free ride at that
    /// place, on the road blocks around it. It read the whole zone and rode
    /// the region's first route from its start, or the built-in test route.
    #[test]
    fn a_world_with_a_place_alone_is_a_free_ride_there() {
        use ocw_client::menu::places::distance_km;
        use ocw_worldstore::stream::grid;
        use ocw_worldstore::stream::made_up::{ROAD_Z, earth};
        let dir = std::env::temp_dir().join(format!("ocw-place-alone-{}", std::process::id()));
        let mut pkg = earth::vaduz();
        let g = pkg.graph.clone().unwrap();
        pkg.routes = vec![ocw_world::GraphRoute {
            name: "Vaduz - Malbun".into(),
            steps: (g.edges.iter())
                .map(|e| ocw_world::RouteStep::Edge {
                    id: e.id,
                    from_m: 0.0,
                    to_m: e.length_m(),
                })
                .collect(),
            is_loop: false,
            off_road: Default::default(),
        }];
        let pkg = ocw_world::WorldPackage::from_bytes(&pkg.to_bytes()).unwrap();
        let folder = dir.join("earth");
        earth::merge(&folder, "vaduz", &pkg, ocw_worldstore::now_unix_s() - 60);
        let key = dir.join("root.pub.json");
        std::fs::write(&key, earth::root_key().public().to_json()).unwrap();
        let root = folder.join("root.json").display().to_string();
        let at = earth::on_road(&pkg, 30_000.0);
        let place = ocw_worldstore::stream::grid::start_suffix(at.0, at.1);
        let lat_lon = format!("{:.6},{:.6}", at.0, at.1);
        let ride = |world: &str, more: &[&str]| {
            let cache = dir.join("cache").display().to_string();
            let key = key.display().to_string();
            let mut v = vec![
                "--world",
                world,
                "--world-cache",
                &cache,
                "--trust-root",
                &key,
            ];
            v.extend(more);
            build(&args(&v)).unwrap()
        };
        // (The strip's own metres are the opened zone's: `--start` there.)
        let xz = format!("30000,{ROAD_Z}");
        let there = format!("{root}{place}");
        let cases: [(&str, &[&str]); 4] = [
            (&there, &[]),
            (&there, &["--free-ride"]),
            (&there, &["--start-at", &lat_lon]),
            (&root, &["--start-at", &lat_lon]),
        ];
        let mut wrong = Vec::new();
        for (world, more) in cases {
            let s = ride(world, more);
            let free = matches!(
                &s.choice,
                RideChoice::World {
                    mode: WorldMode::FreeRide { .. },
                    ..
                }
            );
            let lean = (s.world.as_ref())
                .is_some_and(|w| w.stream.as_ref().is_some_and(|s| s.lean.is_some()));
            let km = s.free.as_ref().map(|f| {
                let p = f.net.geometry(f.start.edge).point_at(f.start.offset_m);
                distance_km(f.projection.unproject([p[0], p[2]]), at)
            });
            let route = s.free.as_ref().is_some_and(|f| f.plan.is_some());
            if !free || !lean || route || km.is_none_or(|km| km > 0.3) {
                wrong.push(format!(
                    "{world} {more:?}: free {free}, lean {lean}, route {route}, {km:?} km off"
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        // `--start X,Z` alone: a free ride too (its metres are the zone's).
        let s = RideChoice::from_args(&args(&["--world", &root, "--start", &xz]));
        assert!(
            matches!(
                s,
                RideChoice::World {
                    mode: WorldMode::FreeRide { start: Some(_) },
                    ..
                }
            ),
            "{s:?}"
        );
        // In another region than the one the earth opens by itself (its
        // first: Andorra): there, not on the nearest road of that region,
        // 700 km away, without a word (2026-12-28).
        let two = dir.join("two");
        let now = ocw_worldstore::now_unix_s();
        let mut andorra = earth::andorra();
        andorra.routes = pkg.routes.clone();
        let andorra = ocw_world::WorldPackage::from_bytes(&andorra.to_bytes()).unwrap();
        earth::merge(&two, "andorra", &andorra, now - 60);
        earth::merge(&two, "vaduz", &pkg, now - 59);
        let root2 = two.join("root.json").display().to_string();
        let folder2 = two.display().to_string();
        let a = earth::on_road(&andorra, 1_500.0);
        let in_andorra = format!("{root2}{}", grid::start_suffix(a.0, a.1));
        let km_off = |s: &RideSetup| {
            let f = s.free.as_ref().expect("a free ride");
            let p = f.net.geometry(f.start.edge).point_at(f.start.offset_m);
            distance_km(f.projection.unproject([p[0], p[2]]), at)
        };
        let first = ride(&root2, &["--free-ride"]);
        assert!(km_off(&first) > 500.0, "the earth opens in Andorra");
        for world in [&root2, &folder2, &in_andorra] {
            for more in [
                &["--start-at", &lat_lon][..],
                &["--free-ride", "--start-at", &lat_lon],
            ] {
                let km = km_off(&ride(world, more));
                assert!(km < 0.3, "{world} {more:?}: {km} km off");
            }
        }
        // No road near the place: said, never another place.
        let (cache, key) = (dir.join("cache"), key.display().to_string());
        let cache = cache.display().to_string();
        let off = pkg.projection().unproject([30_000.0, ROAD_Z + 5_000.0]);
        let off = format!("{:.6},{:.6}", off.0, off.1);
        let v = [
            "--world",
            &root2,
            "--world-cache",
            &cache,
            "--trust-root",
            &key,
        ];
        let e = build(&args(&[&v[..], &["--start-at", &off]].concat())).err();
        assert_eq!(e.as_deref(), Some(NO_ROAD_NEAR));
        // A route named beside the place is ridden.
        let s = ride(&there, &["--route", "Vaduz - Malbun"]);
        assert!(s.free.unwrap().plan.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Regression: `--world PKG` without a route option rode the built-in
    /// hills test route through the package's terrain (the camera inside a
    /// hillside). Now it rides the package's first route, else a free
    /// ride; any route option keeps winning (the kiosk adds its own
    /// --route-file to a --world from the defaults file).
    #[test]
    fn a_world_alone_rides_its_first_route_or_free() {
        let alone = args(&["--world", "w.ocwpkg"]);
        assert!(alone.world_alone());
        assert_eq!(
            RideChoice::from_args(&alone),
            RideChoice::World {
                world: "w.ocwpkg".into(),
                mode: WorldMode::TestRoute("hills".into())
            },
            "before the package is loaded"
        );
        let (a, note) = world_alone_ride(&alone, Some("Vaduz - Malbun"), true);
        assert!(a.graph_route() && !a.free_ride);
        assert_eq!(a.route.as_deref(), Some("Vaduz - Malbun"));
        assert!(note.contains("first route \"Vaduz - Malbun\""), "{note}");
        assert_eq!(
            RideChoice::from_args(&a),
            RideChoice::World {
                world: "w.ocwpkg".into(),
                mode: WorldMode::Route("Vaduz - Malbun".into())
            }
        );
        let (a, note) = world_alone_ride(&alone, None, true);
        assert!(a.free_ride && !a.graph_route(), "{note}");
        assert!(note.contains("free ride"), "{note}");
        // Without a road graph: the test route as before.
        let (a, note) = world_alone_ride(&alone, Some("R"), false);
        assert!(
            !a.free_ride && !a.graph_route() && a.route.is_none(),
            "{note}"
        );
        // Any ride option is not "alone".
        for more in [
            &["--route-file", "r.route"][..],
            &["--route", "hills"],
            &["--route", "Valley"],
            &["--route-gpx", "t.gpx"],
            &["--free-ride"],
            &["--start", "1,2"],
        ] {
            let v: Vec<&str> = ["--world", "w.ocwpkg"]
                .iter()
                .chain(more)
                .copied()
                .collect();
            assert!(!args(&v).world_alone(), "{more:?}");
        }
        // Without --world the default test route.
        assert_eq!(
            RideChoice::from_args(&args(&[])),
            RideChoice::TestRoute("hills".into())
        );
    }

    /// A joined ride whose route is not one of the package (an older
    /// server riding a hosted ride's uploaded GPX, which sends only the
    /// route's name; the ride of 2026-12-16): the load does not fail –
    /// a free ride until the server's Welcome brings its course. Without
    /// a server the unknown name stays an error.
    #[test]
    fn a_joined_ride_with_an_unknown_server_route_still_loads() {
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
        let graph = RoadGraph {
            vertices: vec![[0.0, 0.0], [800.0, 0.0]],
            edges: vec![Edge {
                id: EdgeId(9),
                from: VertexId(0),
                to: VertexId(1),
                points: vec![[0.0, 0.0], [800.0, 0.0]],
                class: RoadClass::Tertiary,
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
        };
        let pkg = ocw_world::WorldPackage {
            name: "Black Forest".into(),
            origin: (48.5, 8.3),
            tile_size_m: 1000.0,
            samples: 2,
            tiles: Default::default(),
            graph: Some(graph.clone().into()),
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
        };
        let net = Arc::new(RoadNetwork::new(graph));
        let gpx = "Karlsruhe - Buhlbach - Lahr - 137.8 km, elev. gain 1,454 m";
        let joined = args(&[
            "--world",
            "w.ocwpkg",
            "--route",
            gpx,
            "--server",
            "127.0.0.1:47800",
        ]);
        let setup = free_ride_setup(&joined, &pkg, net.clone()).expect("a joined ride loads");
        assert!(setup.plan.is_none(), "a free ride until the Welcome");
        let solo = args(&["--world", "w.ocwpkg", "--route", gpx]);
        let e = free_ride_setup(&solo, &pkg, net).err().unwrap();
        assert!(e.contains("no route"), "{e}");
    }

    /// Spec 3.2.1 *Start point on the globe*, at the ride's layer (11.4.3
    /// T4): a point picked on the globe inside the server's grid zone
    /// becomes *Ride from here*'s `world.open SPEC --start X,Z`, the ride
    /// switch's `--start`, and the local server starts the rider on the
    /// road nearest that point (not on the other road, not at a random
    /// one), heading the way the road allows.
    #[test]
    fn a_start_point_picked_on_the_globe_lands_the_rider_on_that_road() {
        use ocw_client::menu::streamed::StartPick;
        use ocw_world::geo::{Projection, UtmFrame, UtmZone};
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
        use ocw_worldstore::world_list::{ListedArea, ListedKind, ListedWorld};
        let frame = UtmFrame {
            zone: UtmZone::parse("32N").unwrap(),
            easting0: 454_000.0,
            northing0: 5_414_000.0,
        };
        let road = |id: u64, from: u32, to: u32, pts: Vec<[f64; 2]>, name: &str, oneway| Edge {
            id: EdgeId(id),
            from: VertexId(from),
            to: VertexId(to),
            points: pts,
            class: RoadClass::Tertiary,
            name: Some(name.into()),
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway,
            osm_way: id as i64,
            bike: ocw_world::graph::BikeAccess::Open,
            profile: Vec::new(),
        };
        // A road east-west through the origin, and one north-south 1.5 km
        // east of it (a one-way against its own direction: south to north
        // is z falling, the edge runs north to south).
        let graph = RoadGraph {
            vertices: vec![
                [-2000.0, 0.0],
                [2000.0, 0.0],
                [1500.0, -2000.0],
                [1500.0, 2000.0],
            ],
            edges: vec![
                road(
                    1,
                    0,
                    1,
                    vec![[-2000.0, 0.0], [2000.0, 0.0]],
                    "Talstrasse",
                    Oneway::No,
                ),
                road(
                    2,
                    2,
                    3,
                    vec![[1500.0, -2000.0], [1500.0, 2000.0]],
                    "Hauptstrasse",
                    Oneway::Backward,
                ),
            ],
            boundary_vertices: Default::default(),
        };
        let mut pkg = ocw_world::WorldPackage {
            name: "Black Forest (north, Karlsruhe)".into(),
            origin: frame.origin(),
            tile_size_m: 1000.0,
            samples: 2,
            tiles: Default::default(),
            graph: Some(graph.clone().into()),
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
        };
        pkg.projection = Some(Projection::Utm(frame));
        // A package: its start is in the world's metres (a local build's
        // grid takes the same line).
        let spec = "https://files.invalid/worlds/pkg/test/forest/4/manifest.json";
        let listed = ListedWorld {
            title: pkg.name.clone(),
            kind: ListedKind::Package {
                id: "test/forest".into(),
                version: 4,
            },
            spec: spec.into(),
            bytes: 0,
            area_km2: Some(256.0),
            routes: Vec::new(),
            area: Some(ListedArea::Blocks {
                frame,
                blocks: vec![[448, 5408, 16]],
            }),
            names: Vec::new(),
        };
        // The rider clicks 120 m west of the Hauptstrasse, 300 m south of
        // the Talstrasse: the Hauptstrasse is the nearer road.
        let (lat, lon) = frame.unproject([1380.0, 300.0]);
        let pick = StartPick::at(&[listed], true, lat, lon);
        let line = pick.ride_line().expect("inside the built zone");
        assert_eq!(line, format!("world.open \"{spec}\" --start 1380,300"));
        // What the desktop's `world.open` runs.
        let switch = RideChoice::World {
            world: spec.into(),
            mode: WorldMode::FreeRide {
                start: Some(ocw_worldstore::world_list::StartAt::Local([1380.0, 300.0])),
            },
        }
        .to_line();
        assert_eq!(
            switch,
            format!("ride.switch --world \"{spec}\" --free-ride --start 1380,300")
        );
        let net = Arc::new(RoadNetwork::new(graph));
        let setup = free_ride_setup(
            &args(&["--world", "w.ocwpkg", "--free-ride", "--start", "1380,300"]),
            &pkg,
            net.clone(),
        )
        .unwrap();
        let e = net.edge(setup.start.edge);
        assert_eq!(e.name.as_deref(), Some("Hauptstrasse"));
        assert!(!setup.start.forward, "the one-way is ridden its way");
        assert!(
            (setup.start.offset_m - 2300.0).abs() < 1.0,
            "{:?}",
            setup.start
        );
        // A package's pick comes in degrees (its metres are known now):
        // the same road, not a random one; an earth's spec names it.
        let named = format!(
            "https://files.invalid/worlds/earth/versions/2026.12.21.1.json#{lat:.6},{lon:.6}"
        );
        let degrees = format!("{lat:.6},{lon:.6}");
        for by_place in [
            args(&["--world", "w.ocwpkg", "--free-ride", "--start-at", &degrees]),
            args(&["--world", &named, "--free-ride"]),
        ] {
            let at = free_ride_setup(&by_place, &pkg, net.clone()).unwrap().start;
            assert_eq!(at.edge, setup.start.edge);
            assert!((at.offset_m - setup.start.offset_m).abs() < 1.0, "{at:?}");
        }
        // Picked with no road within reach: said, never another place. The
        // command line's `--start` still takes the nearest road.
        let mut far = args(&["--world", "w.ocwpkg", "--free-ride", "--start", "9000,9000"]);
        assert!(free_ride_setup(&far, &pkg, net.clone()).is_ok());
        far.start_picked = true;
        let Err(e) = free_ride_setup(&far, &pkg, net.clone()) else {
            panic!("started far from the pick");
        };
        assert_eq!(e, NO_ROAD_NEAR);
        // The local server puts the rider there.
        let mut server = ocw_server::GameServer::new(
            ocw_server::Course::FreeRide {
                net: net.clone(),
                start: setup.start,
            },
            ocw_server::ServerConfig {
                bots: 0,
                ..Default::default()
            },
        );
        let conn = server.connect();
        server.handle(
            conn,
            &ocw_protocol::encode(&ocw_protocol::client_message(
                ocw_protocol::v1::client_message::Msg::Hello(ocw_protocol::v1::Hello {
                    protocol_version: ocw_protocol::PROTOCOL_VERSION,
                    display_name: "Ada Rider".into(),
                    profile: Some(ocw_core::RiderProfile::default().into()),
                    ..Default::default()
                }),
            )),
        );
        for _ in 0..5 {
            server.tick();
        }
        let places = server.session().places();
        assert_eq!(places.len(), 1, "{places:?}");
        let [x, z] = places[0];
        assert!(
            (x - 1500.0).abs() < 4.0 && (z - 300.0).abs() < 4.0,
            "{x} {z}"
        );
        // On the map: the rider is where the globe's road point is.
        let (rlat, rlon) = Projection::Utm(frame).unproject([x, z]);
        assert!(ocw_world::geo::ellipsoid_distance_m((rlat, rlon), (lat, lon)) < 125.0);
    }

    #[test]
    fn stored_route_length_sums_the_edges() {
        let r = ocw_world::GraphRoute {
            name: "r".into(),
            steps: vec![
                ocw_world::RouteStep::Edge {
                    id: ocw_world::graph::EdgeId(1),
                    from_m: 0.0,
                    to_m: 120.0,
                },
                ocw_world::RouteStep::Turnaround,
                ocw_world::RouteStep::Edge {
                    id: ocw_world::graph::EdgeId(1),
                    from_m: 120.0,
                    to_m: 20.0,
                },
            ],
            is_loop: false,
            off_road: Default::default(),
        };
        assert_eq!(graph_route_length_m(&r), 220.0);
    }

    /// The desktop's memory on the Black Forest north grid (2026-12-15):
    /// the ride's road network copied the world set's joined graph (172 MB
    /// there). It shares it.
    #[test]
    fn the_ride_network_shares_the_world_sets_graph() {
        let pkg = Arc::new(crate::world_stream::tests::package());
        let hood = ocw_worldstore::Neighbourhood {
            set: ocw_world::WorldSet::new("local/streamtown", pkg.clone()),
            specs: vec!["streamtown.ocwpkg".into()],
            identities: Vec::new(),
            log: Vec::new(),
            worlds: Vec::new(),
        };
        let parts = whole_parts(&pkg, &hood);
        let net = parts.net.expect("a road network");
        assert!(std::ptr::eq(net.graph(), hood.set.graph().unwrap()));
    }
}
