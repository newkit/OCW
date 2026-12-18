//! A bot crossing the UTM zone seam at 12 E (spec 4.7.5 E3): the game
//! server rides a world of two zones (32N home, 33N joined through the
//! rotated frame) in its session's metres – the start zone's – and its
//! bots ride across the meridian and on into the next zone without a
//! U-turn; the riders' places, turned into latitude / longitude by the
//! zone they lie in, move on smoothly across the seam.

use std::sync::Arc;

use ocw_server::{Course, GameServer, ServerConfig};
use ocw_world::RoadNetwork;
use ocw_world::geo::ellipsoid_distance_m;
use ocw_world::ride_frame::ZoneFrames;
use ocw_world::ride_frame::made_up::{HALF_M, lon_at, seam_world, west_proj};

#[test]
fn bots_ride_across_the_zone_seam_without_a_u_turn() {
    let set = seam_world();
    let frames = ZoneFrames::of(&set);
    let net = Arc::new(RoadNetwork::new(set.graph().unwrap().clone()));
    // The start: 3 km before the seam, riding east.
    let edge = (HALF_M / 1000.0) as usize - 3;
    let mut s = GameServer::new(
        Course::FreeRide {
            net,
            start: ocw_sim::FreeRideStart {
                edge,
                offset_m: 10.0,
                forward: true,
            },
        },
        ServerConfig {
            bots: 2,
            geo_projection: Some(west_proj()),
            ..Default::default()
        },
    );
    let bots = s.session().bots();
    assert_eq!(bots.len(), 2);
    let past = lon_at(2500.0);
    let mut last: Vec<Option<((f64, f64), f64)>> = vec![None; bots.len()];
    let mut crossed = vec![false; bots.len()];
    // At most 40 minutes of riding (50 Hz).
    for tick in 0..120_000u32 {
        let _ = s.tick();
        if tick % 50 != 0 {
            continue;
        }
        let snap = s.session().snapshot();
        for (i, id) in bots.iter().enumerate() {
            let r = snap.iter().find(|r| r.id == *id).expect("bot in snapshot");
            let d = r.state.distance;
            let p = s
                .session()
                .path(*id)
                .map(|path| {
                    let q = ocw_world::Track::sample(path, d).position;
                    [q[0], q[2]]
                })
                .expect("free-ride path");
            let geo = frames.geo(p);
            if let Some((g0, d0)) = last[i] {
                // Eastwards all the way: no U-turn at the seam.
                assert!(
                    geo.1 >= g0.1 - 1e-9,
                    "bot {i} turned back at {:.5} E (tick {tick})",
                    geo.1
                );
                // A second's ride is as long on the ground as on the path
                // (no jump at the seam; the grid's scale is within 0.1 %).
                let step = ellipsoid_distance_m(g0, geo);
                assert!(
                    (step - (d - d0)).abs() < 0.01 * (d - d0) + 0.05,
                    "bot {i}: {step} m on the ground for {} m ridden",
                    d - d0
                );
            }
            last[i] = Some((geo, d));
            if geo.1 > past {
                crossed[i] = true;
            }
        }
        if crossed.iter().all(|c| *c) {
            break;
        }
    }
    assert!(
        crossed.iter().all(|c| *c),
        "every bot rode 2.5 km into 33N: {crossed:?}"
    );
    // No turnaround planned before the east end of the road.
    for id in &bots {
        let path = s.session().path(*id).unwrap();
        let d = s
            .session()
            .snapshot()
            .iter()
            .find(|r| r.id == *id)
            .unwrap()
            .state
            .distance;
        if let Some((at, _)) = path.turnaround_ahead(d) {
            let q = ocw_world::Track::sample(path, at).position;
            let (_, lon) = frames.geo([q[0], q[2]]);
            assert!(lon > lon_at(HALF_M - 200.0), "turns at {lon:.5} E");
        }
    }
}
