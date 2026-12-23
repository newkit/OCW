//! Spec 4.7.5 E2 part 2: "too far from this room's riders" – a rider who
//! rides out of the room's bound on a lean grid world is told by the
//! server (a `RoomBoundNotice` to that rider alone) and the client shows
//! the line both apps draw as the ride's notice, until the rider is back.

use super::*;
use ocw_world::grid::feed::{RoomBound, TOO_FAR_TEXT};
use ocw_worldstore::stream::made_up;

/// The made-up strip (seven 8 km blocks) loaded lean by the game server
/// from a start at x = 1 km, its room bound 3 km around the start; the
/// client rides the server's network.
fn strip_harness(dir: &std::path::Path) -> Harness {
    let (index, _) = made_up::write_grid(dir, "2026.12.18", 2000.0, 500);
    let spec = format!("{}#32N", index.display());
    let opts = ocw_worldstore::LoadOptions {
        allow_unsigned: true,
        ..ocw_worldstore::LoadOptions::new(
            Default::default(),
            ocw_worldstore::WorldCache::new(dir.join("cache")),
        )
    };
    let start = (1000.0, made_up::ROAD_Z);
    let (course, _, _) = ocw_server::worlds::load_course_from(
        &spec,
        ocw_server::worlds::CourseRoute::Free,
        &opts,
        false,
        1,
        true,
        Some(ocw_server::worlds::StartPlace::Local(start.0, start.1)),
    )
    .unwrap();
    let ocw_server::Course::FreeRide { net, .. } = &course else {
        panic!("a free ride");
    };
    let net = net.clone();
    net.tile_feed()
        .expect("lean")
        .set_room_bound(RoomBound::Radius {
            centre: [start.0, start.1],
            radius_m: 3000.0,
        });
    let server = GameServer::new(
        course,
        ServerConfig {
            allow_dev_commands: true,
            bots: 0,
            start_m: 0.0,
            voice: None,
            ..Default::default()
        },
    );
    Harness::with(
        server,
        ClientCore::free_ride(net, "Ada Rider", RiderProfile::default()),
    )
}

#[test]
fn a_rider_beyond_the_rooms_bound_is_told_too_far() {
    let dir = tempfile_dir("room-bound");
    let mut h = strip_harness(&dir);
    h.ride(150.0, 2.0);
    let own = h.client.rider_id().expect("joined");
    assert_eq!(h.client.room_bound_notice(), None, "at the start");
    // 6 km east of the start: 3 km beyond the bound (its block is loaded).
    assert!(
        h.server
            .session_mut_for_tests()
            .teleport_to(own, 7000.0, made_up::ROAD_Z)
    );
    h.ride(150.0, 1.5);
    assert_eq!(h.client.room_bound_notice(), Some(TOO_FAR_TEXT));
    assert_eq!(h.client.notice().as_deref(), Some(TOO_FAR_TEXT));
    // What both apps draw (`view::fill`, the shared view).
    let mut view = ocw_render::RideView::new(route());
    crate::view::fill(
        &mut view,
        &h.client,
        h.time_s,
        h.time_s,
        0.0,
        Default::default(),
        false,
    );
    assert_eq!(view.notice.as_deref(), Some(TOO_FAR_TEXT));
    // Back within the bound: the line goes.
    assert!(
        h.server
            .session_mut_for_tests()
            .teleport_to(own, 1500.0, made_up::ROAD_Z)
    );
    h.ride(150.0, 1.5);
    assert_eq!(h.client.room_bound_notice(), None, "back in");
    assert_ne!(h.client.notice().as_deref(), Some(TOO_FAR_TEXT));
    let _ = std::fs::remove_dir_all(&dir);
}

pub(super) fn tempfile_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ocw-client-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
