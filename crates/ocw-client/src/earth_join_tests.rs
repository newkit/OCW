//! End to end on the earth root (spec 4.7.5 *E4d – built*): a game server
//! on a made-up earth folder, its join info as `/join.json` names it, and a
//! `ClientCore` that follows the join info – the pinned version's file at
//! the join's start, checked against `earth_root_sha256` – joins, is
//! welcomed on the same version and rides at the start. Made-up earth,
//! keys and riders.

use std::sync::Arc;
use std::time::Duration;

use ocw_core::RiderProfile;
use ocw_devices::DeviceEvent;
use ocw_protocol::v1;
use ocw_server::{GameServer, ServerConfig};
use ocw_worldstore::stream::made_up::earth as made_up;

use crate::client::ClientCore;
use crate::public::JoinInfo;

const SITE: &str = "https://files.invalid";

/// A scratch folder removed at the end (no tempfile in this crate).
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let p = std::env::temp_dir().join(format!("ocw-earth-join-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn opts(dir: &std::path::Path) -> ocw_worldstore::LoadOptions {
    ocw_worldstore::LoadOptions::new(
        made_up::trust(),
        ocw_worldstore::WorldCache::new(dir.join("cache")),
    )
}

/// The site's URL of a file in `earth` mapped back to the folder (the
/// files site serves the earth folder at `<origin>/worlds/earth/`).
fn local(earth: &std::path::Path, url: &str) -> String {
    let rel = url
        .strip_prefix(&format!("{SITE}/worlds/earth/"))
        .unwrap_or_else(|| panic!("{url} is on the files site"));
    format!("{}/{rel}", earth.display())
}

#[test]
fn a_client_joins_an_earth_server_by_its_join_info_and_rides_at_the_start() {
    let tmp = Scratch::new();
    let earth = tmp.path().join("worlds").join("earth");
    let now = ocw_server::unix_now_ms() / 1000;
    made_up::merge(&earth, "vaduz", &made_up::vaduz(), now);
    let (version, root_sha) = made_up::merge(&earth, "andorra", &made_up::andorra(), now + 1);
    let start = made_up::on_road(&made_up::andorra(), 6000.0);

    // The server: the earth's newest root at the start, as `ocw-server
    // --world …/earth/root.json#LAT,LON` opens it.
    let spec = format!(
        "{}/root.json{}",
        earth.display(),
        ocw_worldstore::stream::grid::start_suffix(start.0, start.1)
    );
    let (course, change, origin) = ocw_server::worlds::load_course_from(
        &spec,
        ocw_server::worlds::CourseRoute::Free,
        &opts(tmp.path()),
        false,
        7,
        true,
        None,
    )
    .unwrap();
    let grid = change.grid.clone().expect("an earth version");
    assert!(grid.earth);
    assert_eq!(
        (grid.version.as_str(), grid.root_sha256.as_slice()),
        (version.as_str(), &root_sha.0[..])
    );
    let mut server = GameServer::new(
        course,
        ServerConfig {
            voice: None,
            world_grid: change.grid.clone(),
            ..Default::default()
        },
    );
    server.set_geo_projection(Some(origin));
    let p = server.session().start_place().expect("a start");
    let (lat, lon) = origin.unproject(p);

    // Its join info (what `ocw-server` serves as /join.json).
    let served = ocw_server::net::JoinInfo {
        webtransport: "https://203.0.113.7:47801".into(),
        cert_hashes: vec!["ab".repeat(32)],
        earth_version: Some(grid.version.clone()),
        earth_root_sha256: Some(root_sha.to_string()),
        start: Some(ocw_server::net::JoinStart::new(
            lat,
            lon,
            Some("Made-up Road".into()),
        )),
        join: Some(format!("ocw://203.0.113.7?cert={}", "cd".repeat(32))),
        ..Default::default()
    }
    .with_query();
    let text = serde_json::to_string(&served).unwrap();

    // The client: the join info read as the apps do, the pinned version's
    // file opened at the start and checked against the named hash.
    let info = JoinInfo::parse(&text).unwrap();
    let url = info
        .earth_root_url(&format!("{SITE}/join.json"))
        .expect("an earth");
    assert!(
        url.starts_with(&format!("{SITE}/worlds/earth/versions/{version}.json#")),
        "{url}"
    );
    let (theirs, their_change, _) = ocw_server::worlds::load_course_from(
        &local(&earth, &url),
        ocw_server::worlds::CourseRoute::Free,
        &opts(tmp.path()),
        false,
        7,
        true,
        None,
    )
    .unwrap();
    let their_grid = their_change.grid.clone().unwrap();
    assert_eq!(
        Some(ocw_world::manifest::Hex(
            their_grid.root_sha256.clone().try_into().unwrap()
        )),
        info.earth_pin(),
        "the version the join info pins"
    );
    let ocw_server::Course::FreeRide { net, .. } = theirs else {
        panic!("a free ride");
    };
    let mut client = ClientCore::free_ride(Arc::clone(&net), "Ada Rider", RiderProfile::default());
    client.set_world_grid(Some(their_grid));

    // Joined over the in-memory link: welcomed on the same version.
    let conn = server.connect();
    let mut welcomed = false;
    for reply in server.handle(conn, &client.hello()) {
        if let Ok(v1::server_message::Msg::Welcome(w)) = ocw_protocol::decode_server(&reply) {
            assert_eq!(w.world_grid.as_ref(), change.grid.as_ref());
            welcomed = true;
        }
        client.on_server_message(&reply, 0.0);
    }
    assert!(welcomed);
    assert!(client.rider_id().is_some(), "joined");
    assert_eq!(client.world_version_note(), None, "the same earth version");

    // Riding 20 s at 220 W from the start.
    let mut t = 0.0;
    for _ in 0..(20 * ocw_core::SIM_TICK_HZ) {
        if (t * 4.0_f64).fract() < 1e-9
            && let Some(s) = client.on_device_event(DeviceEvent::Power {
                watts: 220.0,
                cadence_rpm: Some(90.0),
                timestamp: Duration::from_secs_f64(t),
            })
        {
            for r in server.handle(conn, &s) {
                client.on_server_message(&r, t);
            }
        }
        for m in server.tick() {
            client.on_server_message(&m, t);
        }
        for (_, m) in server.take_directed() {
            client.on_server_message(&m, t);
        }
        client.predict_step();
        t = ((t + ocw_core::SIM_DT) * 1000.0).round() / 1000.0;
    }
    let id = client.rider_id().unwrap();
    let ours = server.session().rider_state(id).expect("riding");
    assert!(ours.speed > 4.0, "{} m/s", ours.speed);
    assert!(
        ours.distance > 60.0 && ours.distance < 400.0,
        "rode on from the start: {} m",
        ours.distance
    );
    assert!(
        (client.state().speed - ours.speed).abs() < 0.5,
        "the prediction agrees: client {} m/s, server {} m/s",
        client.state().speed,
        ours.speed
    );
    // The start is the join's start, on the made-up road near Andorra.
    let d_lat = (lat - start.0) * 111_000.0;
    let d_lon = (lon - start.1) * 111_000.0 * start.0.to_radians().cos();
    assert!((d_lat * d_lat + d_lon * d_lon).sqrt() < 50.0);
}

/// Riding with others at a picked place (spec 3.2.1), from the menu's row
/// to the ride: the server's join info shows its room 3 km from the pick,
/// the row joins it, and the rider rides from the picked place – on an
/// older server (it knows no start places) from the room's start.
#[test]
fn a_pick_near_a_room_joins_it_and_rides_from_the_picked_place() {
    use crate::menu::pages::Activate;
    use crate::menu::rooms::{RoomsNow, WITH_OTHERS};
    use crate::menu::streamed::{PickPlace, StartPick, pick_rows};
    let tmp = Scratch::new();
    let earth = tmp.path().join("worlds").join("earth");
    let now = ocw_server::unix_now_ms() / 1000;
    let (version, root_sha) = made_up::merge(&earth, "andorra", &made_up::andorra(), now);
    let start = made_up::on_road(&made_up::andorra(), 3000.0);
    let pick = made_up::on_road(&made_up::andorra(), 6000.0);
    let suffix = ocw_worldstore::stream::grid::start_suffix(start.0, start.1);
    for old in [false, true] {
        let load = || {
            ocw_server::worlds::load_course_from(
                &format!("{}/root.json{suffix}", earth.display()),
                ocw_server::worlds::CourseRoute::Free,
                &opts(tmp.path()),
                false,
                7,
                true,
                None,
            )
            .unwrap()
        };
        let (course, change, origin) = load();
        let mut server = GameServer::new(
            course,
            ServerConfig {
                voice: None,
                world_grid: change.grid.clone(),
                ..Default::default()
            },
        );
        server.set_geo_projection(Some(origin));
        let served = ocw_server::net::JoinInfo {
            webtransport: "https://203.0.113.7:47801".into(),
            cert_hashes: vec!["ab".repeat(32)],
            earth_version: Some(version.clone()),
            earth_root_sha256: Some(root_sha.to_string()),
            start: Some(ocw_server::net::JoinStart::new(start.0, start.1, None)),
            join: Some(format!("ocw://203.0.113.7?cert={}", "cd".repeat(32))),
            riders: 2,
            any_start: !old && server.starts_at_place(),
            ..Default::default()
        }
        .with_query();
        let rooms = RoomsNow {
            info: Some(JoinInfo::parse(&serde_json::to_string(&served).unwrap()).unwrap()),
            ..Default::default()
        };
        let row = pick_rows(
            &StartPick {
                lat: pick.0,
                lon: pick.1,
                place: PickPlace::Built {
                    spec: format!(
                        "{SITE}/worlds/earth/root.json{}",
                        ocw_worldstore::stream::grid::start_suffix(pick.0, pick.1)
                    ),
                    title: "Andorra".into(),
                    start: None,
                    road: None,
                },
            },
            &rooms,
        )
        .remove(1);
        assert_eq!(row.label, WITH_OTHERS);
        let said = row.value.clone().unwrap();
        assert!(
            said.contains("2 riders") && said.contains("3.0 km"),
            "{said}"
        );
        assert_eq!(said.contains("starts"), old, "{said}");
        let Some(Activate::Ask(line)) = row.confirm else {
            panic!("a row to join");
        };
        let words: Vec<&str> = line.split(' ').collect();
        let place = (words[2].parse().unwrap(), words[3].parse().unwrap());

        let ocw_server::Course::FreeRide { net, .. } = load().0 else {
            panic!("a free ride");
        };
        let mut client = ClientCore::free_ride(net, "Bea Climber", RiderProfile::default());
        client.set_world_grid(change.grid.clone());
        client.set_start_at(Some(place));
        let mut hello = client.hello();
        if old {
            // What an older server reads of it: nothing of the place.
            let Ok(v1::client_message::Msg::Hello(mut h)) = ocw_protocol::decode_client(&hello)
            else {
                panic!("a hello");
            };
            assert!(h.start_at.take().is_some());
            hello = ocw_protocol::encode(&ocw_protocol::client_message(
                v1::client_message::Msg::Hello(h),
            ));
        }
        let conn = server.connect();
        for r in server.handle(conn, &hello) {
            client.on_server_message(&r, 0.0);
        }
        let id = client.rider_id().expect("joined");
        for i in 0..100 {
            for m in server.tick() {
                client.on_server_message(&m, f64::from(i) * 0.02);
            }
            for (_, m) in server.take_directed() {
                client.on_server_message(&m, f64::from(i) * 0.02);
            }
            client.predict_step();
        }
        assert!(server.session().rider_state(id).is_some());
        let at = server.session().places()[0];
        let want = origin.project(
            if old { start.0 } else { pick.0 },
            if old { start.1 } else { pick.1 },
        );
        assert!(
            (at[0] - want[0]).hypot(at[1] - want[1]) < 60.0,
            "old server {old}: {at:?}, not {want:?}"
        );
        // And they see themselves there.
        let own = client.track().sample(client.state().distance).position;
        assert!(
            (own[0] - want[0]).hypot(own[2] - want[1]) < 60.0,
            "the rider sees themselves at {own:?}"
        );
    }
}
