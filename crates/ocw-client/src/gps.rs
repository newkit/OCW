//! The local rider's GPS position for the HUD (spec §3.2).

use ocw_sim::RiderState;
use ocw_world::Track;
use ocw_world::geo::Projection;

/// (lat °, lon °, altitude m) of a rider at `state` on `track`, whose local
/// metres are placed on the globe by `geo` (the package's projection, spec
/// 4.7.3 KP); `None` without one (built-in test routes). The same position
/// as the ride recording's.
pub fn position(
    track: &dyn Track,
    geo: Option<Projection>,
    state: &RiderState,
) -> Option<(f64, f64, f64)> {
    let geo = geo?;
    let p = track
        .sample(state.distance)
        .offset_position(state.lateral_offset);
    let (lat, lon) = geo.unproject([p[0], p[2]]);
    Some((lat, lon, p[1]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::Route;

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
            position(&route, route.geo_projection(), &state(100.0, 0.0)),
            None
        );
    }

    #[test]
    fn round_trips_with_the_projection() {
        let origin = (47.15, 9.55);
        let route = Route::test_loop().with_geo_origin(origin);
        let s = state(250.0, 1.5);
        let (lat, lon, alt) = position(&route, route.geo_projection(), &s).unwrap();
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
        let (lat, lon, _) = position(&route, route.geo_projection(), &s).unwrap();
        let at = route.sample(250.0).offset_position(1.5);
        let back = p.project(lat, lon);
        assert!((back[0] - at[0]).abs() < 1e-6 && (back[1] - at[2]).abs() < 1e-6);
        // The local rule around the same origin would put it elsewhere.
        let (o_lat, o_lon) = p.origin();
        let wrong = Projection::local(o_lat, o_lon).project(lat, lon);
        assert!((wrong[0] - at[0]).abs() + (wrong[1] - at[2]).abs() > 0.01);
    }
}
