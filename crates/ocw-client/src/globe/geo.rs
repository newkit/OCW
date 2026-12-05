//! Sphere maths of the globe: latitude / longitude ↔ unit vectors, angles,
//! great-circle interpolation (km, the Earth as a sphere – the globe is a
//! picture, not a survey).

/// The globe's radius (km; the mean Earth radius).
pub const EARTH_RADIUS_KM: f64 = 6371.0;

pub fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn length(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

/// `a` scaled to length 1 (zero stays zero).
pub fn normalize(a: [f64; 3]) -> [f64; 3] {
    let l = length(a);
    if l > 0.0 { scale(a, 1.0 / l) } else { a }
}

/// The unit vector of (lat, lon) in degrees: +Y north, +Z at (0, 0), +X at
/// (0, 90 E).
pub fn unit(lat: f64, lon: f64) -> [f64; 3] {
    let (p, l) = (lat.to_radians(), lon.to_radians());
    [p.cos() * l.sin(), p.sin(), p.cos() * l.cos()]
}

/// (lat, lon) in degrees of a direction.
pub fn lat_lon(v: [f64; 3]) -> (f64, f64) {
    let n = normalize(v);
    (
        n[1].clamp(-1.0, 1.0).asin().to_degrees(),
        n[0].atan2(n[2]).to_degrees(),
    )
}

/// The angle between two directions (radians).
pub fn angle(a: [f64; 3], b: [f64; 3]) -> f64 {
    length(cross(a, b)).atan2(dot(a, b))
}

/// Great-circle distance between two points (km).
pub fn distance_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    angle(unit(a.0, a.1), unit(b.0, b.1)) * EARTH_RADIUS_KM
}

/// The point `t` of the way along the great circle from `a` to `b` (unit
/// vectors).
pub fn slerp(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    let w = angle(a, b);
    if w < 1e-9 {
        return a;
    }
    let s = w.sin();
    if s.abs() < 1e-9 {
        // Opposite points: any great circle; lerp then renormalise.
        return normalize(add(scale(a, 1.0 - t), scale(b, t)));
    }
    add(
        scale(a, ((1.0 - t) * w).sin() / s),
        scale(b, (t * w).sin() / s),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_round_trips() {
        for (a, b) in [(0.0, 0.0), (48.0, 8.0), (-33.9, 151.2), (89.0, -170.0)] {
            let (x, y) = lat_lon(unit(a, b));
            assert!((x - a).abs() < 1e-9 && (y - b).abs() < 1e-9);
        }
        assert_eq!(unit(0.0, 0.0), [0.0, 0.0, 1.0]);
        let e = unit(0.0, 90.0);
        assert!((e[0] - 1.0).abs() < 1e-12);
    }

    #[test]
    fn distances() {
        // Karlsruhe – Freiburg im Breisgau, about 130 km.
        let d = distance_km((49.009, 8.404), (47.999, 7.842));
        assert!((d - 120.0).abs() < 10.0, "{d}");
        let q = distance_km((0.0, 0.0), (0.0, 90.0));
        assert!((q - EARTH_RADIUS_KM * std::f64::consts::FRAC_PI_2).abs() < 1e-6);
        let m = slerp(unit(0.0, 0.0), unit(0.0, 90.0), 0.5);
        let (a, b) = lat_lon(m);
        assert!(a.abs() < 1e-9 && (b - 45.0).abs() < 1e-9);
    }
}
