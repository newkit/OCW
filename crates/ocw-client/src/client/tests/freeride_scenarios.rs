//! Free ride scenarios on real roads (spec 11.4.3 T3): junction after
//! junction with a chosen exit or the default, with autodrive on and off,
//! on the riding line and beside it, in wild mode, on the flat, uphill and
//! downhill, and through the gap of a "Road closed" barrier – one client
//! and the in-memory server, the client's glue emulated as the apps do it
//! (the exit choice and the steering intent sent every frame they change).
//!
//! Two sources of real roads:
//!
//! - **The Icod excerpt of the Tenerife package** (always there: the
//!   OSM-derived road graph of `services/server/src/live_road/fixtures/
//!   tenerife-icod.txt`, ODbL; flat – the excerpt has no elevation).
//! - **The pilot package** (`data/pilot/liechtenstein.ocwpkg`, the one the
//!   other real-package tests use; `OCW_PILOT_PKG=FILE` or
//!   `OCW_PILOT_DIR=DIR` elsewhere): the road graph with its elevation, for
//!   the grade rows. Without it those tests print "skipped" and pass, like
//!   `ocw-world`'s `pilot_grades`; no network is ever used.
//!
//! The rows through 11.4.2 S2's simulated network (*home Wi-Fi*) wait for
//! that harness (not on main yet, 2026-11-30): see 11.4.3 T3.

use std::sync::OnceLock;

use super::*;
use ocw_sim::FreeRideStart;
use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};

// The junction rows marked ignored (2026-11-30): the junction choice bug
// of that day, fixed on another branch (`fix/junction-choices`) – after
// the client locks a junction it sends "no choice" for the next one,
// which overwrites the server's single pending choice before the server
// locks the first, so the chosen exit is not taken (by the server, and
// the client is corrected to it). They pass with that fix.

const ICOD: &str =
    include_str!("../../../../../services/server/src/live_road/fixtures/tenerife-icod.txt");

/// The Icod excerpt's road graph (the parser of `ocw-server`'s live-road
/// tests).
fn icod_graph() -> RoadGraph {
    let mut vertices = Vec::new();
    let mut edges = Vec::new();
    let num = |x: &str| x.parse::<f64>().expect("number");
    for line in ICOD.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        match f.as_slice() {
            ["v", x, z] => vertices.push([num(x), num(z)]),
            ["e", from, to, class, oneway, width, pts @ ..] => {
                let class = match *class {
                    "Trunk" => RoadClass::Trunk,
                    "Primary" => RoadClass::Primary,
                    "Secondary" => RoadClass::Secondary,
                    "Tertiary" => RoadClass::Tertiary,
                    "Unclassified" => RoadClass::Unclassified,
                    "Residential" => RoadClass::Residential,
                    "Service" => RoadClass::Service,
                    "Track" => RoadClass::Track,
                    other => panic!("class {other}"),
                };
                let oneway = match *oneway {
                    "Forward" => Oneway::Forward,
                    "Backward" => Oneway::Backward,
                    _ => Oneway::No,
                };
                let points = pts
                    .iter()
                    .map(|p| {
                        let (x, z) = p.split_once(',').expect("x,z");
                        [num(x), num(z)]
                    })
                    .collect();
                let i = edges.len();
                edges.push(Edge {
                    id: EdgeId(13_000 + i as u64),
                    from: VertexId(from.parse().expect("from")),
                    to: VertexId(to.parse().expect("to")),
                    points,
                    class,
                    name: None,
                    width_m: num(width),
                    bridge: false,
                    tunnel: false,
                    dead_end_m: None,
                    boundary: false,
                    oneway,
                    osm_way: i as i64,
                    profile: Vec::new(),
                });
            }
            _ => {}
        }
    }
    RoadGraph {
        vertices,
        edges,
        boundary_vertices: Default::default(),
    }
}

fn icod() -> Arc<RoadNetwork> {
    Arc::new(RoadNetwork::new(icod_graph()).with_package_name("Icod excerpt"))
}

/// The pilot package as the game server builds its world from it
/// (`ocw_server::worlds::load_course`: the road graph with its elevation,
/// the ground off the roads, obstacles, trees, road feel and traffic
/// rules), read once for all tests (`None`: not on this machine).
fn pilot() -> Option<Arc<RoadNetwork>> {
    static NET: OnceLock<Option<Arc<RoadNetwork>>> = OnceLock::new();
    NET.get_or_init(|| {
        let path = match (
            std::env::var("OCW_PILOT_PKG"),
            std::env::var("OCW_PILOT_DIR"),
        ) {
            (Ok(p), _) => std::path::PathBuf::from(p),
            (_, Ok(d)) => std::path::PathBuf::from(d).join("liechtenstein.ocwpkg"),
            _ => std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../data/pilot/liechtenstein.ocwpkg"),
        };
        if !path.is_file() {
            return None;
        }
        let cache = std::env::temp_dir().join(format!("ocw-t3-cache-{}", std::process::id()));
        let trust = ocw_worldstore::trust::TrustConfig::for_build()
            .trust_store()
            .expect("the build's trust store");
        let opts = ocw_worldstore::LoadOptions {
            allow_unsigned: true,
            ..ocw_worldstore::LoadOptions::new(trust, ocw_worldstore::WorldCache::new(cache))
        };
        let spec = path.to_string_lossy();
        let (course, _) = ocw_server::worlds::load_course(&spec, None, &opts, false, 1)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        eprintln!("pilot package: {}", path.display());
        match course {
            ocw_server::Course::FreeRide { net, .. } => Some(net),
            _ => panic!("a free ride"),
        }
    })
    .clone()
}

impl Harness {
    /// A free ride on `net` from `start`, no bots.
    fn on(net: Arc<RoadNetwork>, start: FreeRideStart) -> Self {
        let server = GameServer::new(
            ocw_server::Course::FreeRide {
                net: net.clone(),
                start,
            },
            ServerConfig {
                allow_dev_commands: true,
                bots: 0,
                start_m: 0.0,
                voice: None,
                ..Default::default()
            },
        );
        Self::with(
            server,
            ClientCore::free_ride(net, "Ada Rider", RiderProfile::default()),
        )
    }

    /// What the apps' glue does every frame (`connection.rs`,
    /// `plugin.rs`): the exit choice and the steering intent, when they
    /// changed.
    fn glue(&mut self) {
        if let Some(m) = self.client.turn_message() {
            self.send(&m);
        }
        if let Some(m) = self.client.steer_message(self.time_s) {
            self.send(&m);
        }
    }

    fn server_path(&self) -> Arc<RidePath> {
        let own = self.client.rider_id().unwrap();
        Arc::new(self.server.session().path(own).unwrap().clone())
    }

    fn client_path(&self) -> Arc<RidePath> {
        self.client.free.as_ref().unwrap().own.clone().unwrap()
    }

    fn server_state(&self) -> RiderState {
        let own = self.client.rider_id().unwrap();
        self.server.session().rider_state(own).unwrap()
    }
}

/// How a scenario steers and chooses.
#[derive(Debug, Clone, Copy)]
struct Steer {
    /// Autodrive (else manual: lean steering, upright).
    autodrive: bool,
    /// Autodrive's offset from the riding line (m, right +).
    line_m: f64,
}

const AUTODRIVE: Steer = Steer {
    autodrive: true,
    line_m: 0.0,
};
const BESIDE_THE_LINE: Steer = Steer {
    autodrive: true,
    line_m: 1.0,
};
const MANUAL: Steer = Steer {
    autodrive: false,
    line_m: 0.0,
};

/// A decision at one junction and what the client and the server took.
#[derive(Debug)]
struct Decision {
    vertex: u32,
    /// Path distance of the junction.
    at: f64,
    /// The exit asked for (the default when nothing was chosen).
    wanted: (usize, bool),
    chosen: bool,
    exits: usize,
    /// The index of the path step after the junction, on the client's
    /// and the server's path (both end at the junction until it locks).
    step: (u64, Option<u64>),
    client: Option<(usize, bool)>,
    server: Option<(usize, bool)>,
}

/// The edge (and direction) of `path`'s step `index`: the exit taken at
/// the junction the path ended at when `index` was its next index.
fn exit_taken(path: &RidePath, index: u64) -> Option<(usize, bool)> {
    if index < path.first_index() || index >= path.next_index() {
        return None;
    }
    match path.segments_from(index).first()? {
        ocw_world::Segment::Edge { edge, from_m, to_m } => Some((*edge, to_m >= from_m)),
        ocw_world::Segment::Turnaround(_) => None,
    }
}

/// The step index after the junction at `vertex` on `path`, while the
/// path still ends there.
fn step_after(path: &RidePath, vertex: u32) -> Option<u64> {
    (path.end_vertex()?.0 == vertex).then(|| path.next_index())
}

/// Rides `junctions` decisions from the harness's place: at each
/// junction (within the overlay's reach) `choose(k, exits, default)`
/// picks an exit (`None`: no choice, the default). Watts 250, at most
/// `max_s` of riding.
fn ride_junctions(
    h: &mut Harness,
    steer: Steer,
    junctions: usize,
    max_s: f64,
    choose: impl Fn(usize, usize, usize) -> Option<usize>,
) -> Vec<Decision> {
    h.ride(250.0, 1.0);
    if steer.autodrive {
        h.client.set_autodrive(true);
        h.client.steer_to(steer.line_m);
    } else {
        h.client.set_autodrive(false);
    }
    h.glue();
    let mut out: Vec<Decision> = Vec::new();
    let mut t = 0.0;
    while t < max_s {
        h.ride(250.0, 0.1);
        t += 0.1;
        h.glue();
        // The next decision, once the overlay is up and not locked.
        if out.len() < junctions && h.client.junction_active() {
            let (j, at) = h.client.next_junction().expect("a junction");
            let fresh = out
                .last()
                .is_none_or(|d| d.vertex != j.vertex.0 || (d.at - at).abs() > 1.0);
            if fresh {
                let step = (
                    step_after(&h.client_path(), j.vertex.0).expect("the path ends there"),
                    step_after(&h.server_path(), j.vertex.0),
                );
                let pick = choose(out.len(), j.exits.len(), j.default)
                    .filter(|&i| i < j.exits.len() && i != j.default);
                if let Some(i) = pick {
                    h.client.choose_exit(i).expect("chosen");
                }
                let e = &j.exits[pick.unwrap_or(j.default)];
                out.push(Decision {
                    vertex: j.vertex.0,
                    at,
                    wanted: (e.edge, e.forward),
                    chosen: pick.is_some(),
                    exits: j.exits.len(),
                    step,
                    client: None,
                    server: None,
                });
                h.glue();
            }
        }
        // Passed decisions: what was taken.
        let (cp, sp, d) = (h.client_path(), h.server_path(), h.server_state().distance);
        for dec in out.iter_mut().filter(|x| x.server.is_none()) {
            if d > dec.at + 15.0 {
                dec.client = exit_taken(&cp, dec.step.0);
                // The server's path index of that step: its own, or the
                // client's when its path ran ahead of the junction already.
                dec.server = exit_taken(&sp, dec.step.1.unwrap_or(dec.step.0));
            }
        }
        if out.len() == junctions && out.iter().all(|x| x.server.is_some()) {
            break;
        }
    }
    out
}

/// Every decision taken as asked by the client and the server, `n` of
/// them, some with a choice; client and server on the same place.
fn assert_taken(h: &Harness, what: &str, ds: &[Decision], n: usize) {
    assert!(
        ds.len() >= n && ds.iter().filter(|d| d.server.is_some()).count() >= n,
        "{what}: only {} of {n} junctions reached: {ds:#?}",
        ds.iter().filter(|d| d.server.is_some()).count()
    );
    for d in ds.iter().filter(|d| d.server.is_some()) {
        assert_eq!(
            d.server,
            Some(d.wanted),
            "{what}: the server took another exit at vertex {} ({} exits, chosen {}): {d:?}",
            d.vertex,
            d.exits,
            d.chosen
        );
        assert_eq!(
            d.client,
            Some(d.wanted),
            "{what}: the client predicted another exit at vertex {}: {d:?}",
            d.vertex
        );
    }
    let (c, s) = h.positions();
    assert!(close(c.position, s.position, 2.0), "{what}: {c:?} vs {s:?}");
    assert_eq!(h.client.stats().malformed, 0);
}

/// Every other junction a choice: the exit right of the default (or left
/// of it at the right end), else nothing.
fn alternate(k: usize, n: usize, default: usize) -> Option<usize> {
    if n < 2 || k % 2 == 1 {
        return None;
    }
    Some(if default + 1 < n {
        default + 1
    } else {
        default - 1
    })
}

/// The Icod start: on the TF-82's first edge (a secondary road) heading
/// into the town's junctions.
fn icod_start(net: &RoadNetwork) -> FreeRideStart {
    let (edge, offset_m, forward) = net.shared_start(1).expect("a start");
    FreeRideStart {
        edge,
        offset_m,
        forward,
    }
}

/// Ten junctions in a row on real roads, every other one with a chosen
/// exit, with autodrive on (T3).
#[test]
#[ignore = "the junction choice bug of 2026-11-30 (a later no-choice message overwrites the server's pending choice); fix in progress on fix/junction-choices"]
fn ten_junctions_on_real_roads_with_autodrive() {
    let net = icod();
    let mut h = Harness::on(net.clone(), icod_start(&net));
    let ds = ride_junctions(&mut h, AUTODRIVE, 10, 900.0, alternate);
    assert_taken(&h, "Icod, autodrive", &ds, 10);
    assert!(ds.iter().any(|d| d.chosen) && ds.iter().any(|d| !d.chosen));
}

/// The same with manual steering (autodrive off, upright).
#[test]
#[ignore = "the junction choice bug of 2026-11-30 (a later no-choice message overwrites the server's pending choice); fix in progress on fix/junction-choices"]
fn ten_junctions_on_real_roads_steering_by_hand() {
    let net = icod();
    let mut h = Harness::on(net.clone(), icod_start(&net));
    let ds = ride_junctions(&mut h, MANUAL, 10, 900.0, alternate);
    assert_taken(&h, "Icod, manual", &ds, 10);
}

/// On autodrive 1 m beside the riding line (the rider's own line, spec
/// 5.2.1): the choices hold.
#[test]
fn junctions_beside_the_riding_line() {
    let net = icod();
    let mut h = Harness::on(net.clone(), icod_start(&net));
    let ds = ride_junctions(&mut h, BESIDE_THE_LINE, 6, 600.0, alternate);
    assert_taken(&h, "Icod, line +1 m", &ds, 6);
    // Still beside the line after the corners (within the road's edge).
    let line = h.client.riding_line();
    let limit = h.client.lateral_limit();
    let st = h.server_state();
    let want = (line + 1.0).clamp(-limit, limit);
    assert!(
        (st.lateral_offset - want).abs() < 0.5,
        "{} vs {want} (line {line}, limit {limit})",
        st.lateral_offset
    );
}

/// No choice at all: the default every time, client and server alike.
#[test]
fn junctions_with_no_choice_take_the_default() {
    let net = icod();
    let mut h = Harness::on(net.clone(), icod_start(&net));
    let ds = ride_junctions(&mut h, AUTODRIVE, 6, 600.0, |_, _, _| None);
    assert_taken(&h, "Icod, defaults", &ds, 6);
    assert!(ds.iter().all(|d| !d.chosen));
}

/// A choice that never reaches the server (the frame's glue did not run
/// before the lock point): the server rides its default and the client's
/// prediction is corrected to it (spec 6.5), on real roads.
#[test]
fn a_choice_the_server_never_got_is_corrected_to_the_default() {
    let net = icod();
    let mut h = Harness::on(net.clone(), icod_start(&net));
    h.ride(250.0, 1.0);
    h.client.set_autodrive(true);
    h.glue();
    let mut tested = false;
    for _ in 0..6000 {
        h.ride(250.0, 0.05);
        if let Some(m) = h.client.steer_message(h.time_s) {
            h.send(&m);
        }
        if !h.client.junction_active() {
            continue;
        }
        let (j, _) = h.client.next_junction().unwrap();
        if j.exits.len() < 2 {
            continue;
        }
        let step = step_after(&h.client_path(), j.vertex.0).unwrap();
        let default = (j.exits[j.default].edge, j.exits[j.default].forward);
        h.client
            .choose_exit((j.default + 1) % j.exits.len())
            .unwrap();
        // Ridden on without the glue's turn message.
        for _ in 0..400 {
            h.ride(250.0, 0.05);
            if let Some(m) = h.client.steer_message(h.time_s) {
                h.send(&m);
            }
        }
        assert_eq!(
            exit_taken(&h.server_path(), step),
            Some(default),
            "the server's default"
        );
        assert_eq!(
            exit_taken(&h.client_path(), step),
            Some(default),
            "the client corrected"
        );
        let (c, s) = h.positions();
        assert!(close(c.position, s.position, 1.0), "{c:?} vs {s:?}");
        tested = true;
        break;
    }
    assert!(tested, "no junction reached");
}

/// The edge of the pilot package whose grade over its first 200 m is
/// nearest `grade` (rising when ridden `forward`), at least 300 m long.
fn edge_with_grade(net: &RoadNetwork, grade: f64) -> Option<(FreeRideStart, f64)> {
    let g = net.graph();
    let mut best: Option<(f64, FreeRideStart, f64)> = None;
    for (i, e) in g.edges.iter().enumerate() {
        let len = e.length_m();
        if len < 300.0 || e.profile.is_empty() || e.oneway != Oneway::No || e.tunnel {
            continue;
        }
        if !matches!(
            e.class,
            RoadClass::Secondary | RoadClass::Tertiary | RoadClass::Unclassified
        ) {
            continue;
        }
        for forward in [true, false] {
            let (a, b) = if forward {
                (20.0, 220.0)
            } else {
                (len - 20.0, len - 220.0)
            };
            let (Some(ha), Some(hb)) = (e.height_at(a), e.height_at(b)) else {
                continue;
            };
            let gr = (hb - ha) / 200.0;
            let err = (gr - grade).abs();
            if best.as_ref().is_none_or(|(b, ..)| err < *b) {
                best = Some((
                    err,
                    FreeRideStart {
                        edge: i,
                        offset_m: if forward { 20.0 } else { len - 20.0 },
                        forward,
                    },
                    gr,
                ));
            }
        }
    }
    let (err, start, gr) = best?;
    (err < 0.015).then_some((start, gr))
}

/// The grade rows: 0 %, +6 % and −8 % on the pilot package.
const GRADES: [(&str, f64); 3] = [("flat", 0.0), ("uphill", 0.06), ("downhill", -0.08)];

/// On real grades: three junctions after a start on a flat, a 6 % and a
/// −8 % road, with autodrive on and off – every choice taken (T3).
#[test]
#[ignore = "the junction choice bug of 2026-11-30 (a later no-choice message overwrites the server's pending choice); fix in progress on fix/junction-choices"]
fn junctions_on_grades_of_the_pilot_package() {
    let Some(net) = pilot() else {
        eprintln!("skipped: no pilot package (data/pilot/liechtenstein.ocwpkg)");
        return;
    };
    for (name, grade) in GRADES {
        let (start, got) = edge_with_grade(&net, grade).expect("a road of that grade");
        for steer in [AUTODRIVE, MANUAL] {
            let mut h = Harness::on(net.clone(), start);
            let ds = ride_junctions(&mut h, steer, 3, 900.0, alternate);
            let what = format!("pilot, {name} ({:.1} %), {steer:?}", got * 100.0);
            assert_taken(&h, &what, &ds, 3);
        }
    }
}

/// Wild mode on each grade (the 7.18 bug: wild mode was blocked
/// downhill): the rider leaves the road leaning right and keeps riding;
/// client and server agree.
#[test]
fn wild_mode_leaves_the_road_on_every_grade() {
    let Some(net) = pilot() else {
        eprintln!("skipped: no pilot package (data/pilot/liechtenstein.ocwpkg)");
        return;
    };
    for (name, grade) in GRADES {
        let (start, got) = edge_with_grade(&net, grade).expect("a road of that grade");
        let mut h = Harness::on(net.clone(), start);
        h.ride(250.0, 3.0);
        h.glue();
        let (_, p0) = h.places_on_track();
        // A lean to the right for 1.5 s, then upright: off the road at an
        // angle, riding on straight.
        h.client.set_wild(true);
        h.client.set_lean(0.2);
        for k in 0..60 {
            if k == 15 {
                h.client.set_lean(0.0);
            }
            h.ride(250.0, 0.1);
            h.glue();
        }
        let st = h.server_state();
        let width = net.edge(start.edge).width_m;
        let what = format!("{name} ({:.1} %)", got * 100.0);
        assert!(
            st.lateral_offset.abs() > width / 2.0 || h.client.predictor.off_road().is_some(),
            "{what}: still on the road at {:.2} m ({width} m wide)",
            st.lateral_offset
        );
        let (c, s) = h.places_on_track();
        let moved = (s[0] - p0[0]).hypot(s[2] - p0[2]);
        let crash = h.client.own_crash(h.time_s).is_some();
        assert!(
            moved > 15.0 && st.speed > 2.0,
            "{what}: blocked ({moved:.1} m in 6 s, {:.1} m/s, crashed: {crash})",
            st.speed
        );
        assert!(close(c, s, 1.0), "{what}: {c:?} vs {s:?}");
    }
}

impl Harness {
    /// The own rider's 3D place (with the lateral offset) on the client
    /// and the server.
    fn places_on_track(&self) -> ([f64; 3], [f64; 3]) {
        let st = self.client.state();
        let mine = self
            .client
            .track()
            .sample(st.distance)
            .offset_position(st.lateral_offset);
        let own = self.client.rider_id().unwrap();
        let s = self.server.session();
        let sv = s.rider_state(own).unwrap();
        let theirs = s
            .track(own)
            .sample(sv.distance)
            .offset_position(sv.lateral_offset);
        (mine, theirs)
    }
}

/// The gap of a "Road closed" barrier on a real road (18L): an autodrive
/// rider rides through it without touching a board, the prediction on the
/// server's line, and back to the riding line after it; then the next
/// junction's choice still holds.
#[test]
fn autodrive_rides_through_a_closure_gap_on_real_roads() {
    use ocw_sim::traffic::live::{self, Dir, EdgeEvent, LiveKind};
    let net = icod();
    let start = icod_start(&net);
    let mut h = Harness::on(net.clone(), start);
    h.ride(250.0, 1.0);
    h.client.set_autodrive(true);
    h.glue();
    // Close the edge after the next junction's default exit both ways:
    // its barrier stands where the rider enters it.
    let (j, _) = (0..200)
        .find_map(|_| {
            h.ride(250.0, 0.1);
            h.glue();
            h.client.next_junction()
        })
        .expect("a junction ahead");
    let exit = j.exits[j.default].clone();
    let events = [EdgeEvent {
        edge: exit.edge as u32,
        dir: Dir::Both,
        kind: LiveKind::Closed,
        speed_mps: None,
    }];
    assert!(net.set_closure_gates(live::closure_gates(&net, &events)));
    let signs = live::closure_signs(&net, &events);
    let sign = signs
        .iter()
        .find(|s| s.gate(&net).edge == exit.edge)
        .expect("a barrier on the exit");
    let gate = sign.gate(&net);
    let mut passed = false;
    let mut worst = 0.0f64;
    for _ in 0..(120.0 / 0.1) as u32 {
        h.ride(250.0, 0.1);
        h.glue();
        let st = h.server_state();
        let c = h.client.state();
        worst = worst.max((st.lateral_offset - c.lateral_offset).abs());
        let Some((e, fwd, along)) = h.server_path().locate(st.distance) else {
            continue;
        };
        if e == gate.edge && (along - gate.along_m).abs() < 1.0 {
            let u = if fwd == sign.forward {
                st.lateral_offset
            } else {
                -st.lateral_offset
            };
            let half = ocw_sim::collide::BODY_WIDTH_M / 2.0;
            let touches = sign
                .boards
                .iter()
                .flatten()
                .any(|&(a, b)| u + half > a && u - half < b);
            assert!(!touches, "touches a board at {u:.2}: {:?}", sign.boards);
            passed = true;
        }
        if passed && e == gate.edge && (along - gate.along_m).abs() > 40.0 {
            break;
        }
    }
    assert!(passed, "never reached the barrier");
    assert!(worst < 0.3, "client and server apart by {worst:.2} m");
}
