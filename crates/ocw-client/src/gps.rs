//! The local rider's GPS position for the HUD (spec §3.2).

use ocw_sim::RiderState;
use ocw_world::Track;
use ocw_world::ride_frame::ZoneFrames;

/// (lat °, lon °, altitude m) of a rider at `state` on `track`, whose local
/// metres are placed on the globe by `geo` (the package's projection, spec
/// 4.7.3 KP; across a zone seam each point by its zone, 4.7.5 W1); `None`
/// without one (built-in test routes). The same position as the ride
/// recording's.
pub fn position(
    track: &dyn Track,
    geo: Option<&ZoneFrames>,
    state: &RiderState,
) -> Option<(f64, f64, f64)> {
    let geo = geo?;
    let p = track
        .sample(state.distance)
        .offset_position(state.lateral_offset);
    let (lat, lon) = geo.geo([p[0], p[2]]);
    Some((lat, lon, p[1]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::Route;
    use ocw_world::geo::Projection;

    fn state(distance: f64, lateral_offset: f64) -> RiderState {
        RiderState {
            distance,
            lateral_offset,
            ..RiderState::default()
        }
    }

    #[test]
    fn none_without_a_geo_origin() {
        let route = Route::test_loop();
        assert_eq!(
            position(
                &route,
                route.geo_projection().map(ZoneFrames::single).as_ref(),
                &state(100.0, 0.0)
            ),
            None
        );
    }

    #[test]
    fn round_trips_with_the_projection() {
        let origin = (47.15, 9.55);
        let route = Route::test_loop().with_geo_origin(origin);
        let s = state(250.0, 1.5);
        let (lat, lon, alt) = position(
            &route,
            route.geo_projection().map(ZoneFrames::single).as_ref(),
            &s,
        )
        .unwrap();
        let p = route.sample(250.0).offset_position(1.5);
        let back = Projection::local(origin.0, origin.1).project(lat, lon);
        assert!((back[0] - p[0]).abs() < 1e-6 && (back[1] - p[2]).abs() < 1e-6);
        assert_eq!(alt, p[1]);
        // Plausibly near the origin (the loop is a few hundred metres).
        assert!((lat - origin.0).abs() < 0.05 && (lon - origin.1).abs() < 0.05);
    }

    #[test]
    fn a_utm_package_route_unprojects_with_utm() {
        // Spec 4.7.3 KP: the package's UTM frame, not the local rule.
        let p = Projection::utm_around(49.01, 8.40);
        let route = Route::test_loop().with_projection(p);
        let s = state(250.0, 1.5);
        let (lat, lon, _) = position(
            &route,
            route.geo_projection().map(ZoneFrames::single).as_ref(),
            &s,
        )
        .unwrap();
        let at = route.sample(250.0).offset_position(1.5);
        let back = p.project(lat, lon);
        assert!((back[0] - at[0]).abs() < 1e-6 && (back[1] - at[2]).abs() < 1e-6);
        // The local rule around the same origin would put it elsewhere.
        let (o_lat, o_lon) = p.origin();
        let wrong = Projection::local(o_lat, o_lon).project(lat, lon);
        assert!((wrong[0] - at[0]).abs() + (wrong[1] - at[2]).abs() > 0.01);
    }

    /// Spec 4.7.5 W1 (E3): across the zone seam at 12 E each point turns
    /// into latitude / longitude by its own zone – the GPS line in 33N is
    /// where 33N puts the road, while the start zone's projection alone
    /// drifts off with the distance from the seam.
    #[test]
    fn across_a_zone_seam_each_point_by_its_zone() {
        use ocw_world::ride_frame::made_up::{HALF_M, LAT, lon_at, seam_world, west_proj};
        use std::sync::Arc;
        let set = seam_world();
        let frames = ZoneFrames::of(&set);
        assert!(frames.crosses_zones());
        let net = Arc::new(ocw_world::RoadNetwork::new(set.graph().unwrap().clone()));
        let path = ocw_world::RidePath::start(net, 0, 0.0, true, 0.0, 0);
        let mut path = path;
        let mut d = 0.0;
        while d < 2.0 * HALF_M - 100.0 {
            path.extend(d, &mut |j| j.default);
            d += 500.0;
        }
        // 7 km east of the seam (15 km along the road).
        let s = state(HALF_M + 7000.0, 0.0);
        let (lat, lon, _) = position(&path, Some(&frames), &s).unwrap();
        assert!((lat - LAT).abs() < 1e-5, "{lat}");
        assert!(lon > lon_at(6000.0) && lon < lon_at(8000.0), "{lon}");
        // Exactly where 33N puts the point (its member's own metres).
        let p = path.sample(s.distance).position;
        let own = set.members()[1].frame.invert([p[0], p[2]]);
        let exact = set.members()[1].projection.unproject(own);
        assert!((exact.0 - lat).abs() < 1e-12 && (exact.1 - lon).abs() < 1e-12);
        let only = ZoneFrames::single(west_proj());
        let (lat1, lon1, _) = position(&path, Some(&only), &s).unwrap();
        let off = ocw_world::geo::ellipsoid_distance_m((lat, lon), (lat1, lon1));
        assert!(off > 0.05, "the start zone's projection alone: {off} m off");
    }
}
