//! The globe's camera (spec 4.7.4 R-3): it always looks at the Earth's
//! centre from above a point (lat, lon) at an altitude, north up. Turning
//! moves the point, zooming the altitude; [`GlobeCamera::frame`] finds the
//! view that holds an area with a margin, [`Flight`] the camera's flight
//! to it. The same maths serve the picking (screen → lat / lon) and the
//! drawing of labels (lat / lon → screen).
//!
//! Space: kilometres, the Earth's centre at the origin, +Y the north pole,
//! +Z (0° N, 0° E), +X (0° N, 90° E) – [`super::geo::unit`]. Screen: pixels
//! of the globe's viewport, x right, y down.

use super::geo::{EARTH_RADIUS_KM, add, dot, lat_lon, normalize, scale, slerp, sub, unit};

/// The vertical field of view.
pub const FOV_Y_DEG: f64 = 40.0;
/// The closest the camera comes: about 2 km of ground in the view's
/// height, close enough to pick a street as a ride's start (spec 3.2.1
/// *Start point on the globe*; 12 km before v10.32).
pub const MIN_ALTITUDE_KM: f64 = 3.0;
/// The farthest (the whole Earth small in the view).
pub const MAX_ALTITUDE_KM: f64 = 40_000.0;
/// The view of the whole Earth (it fills about 80 % of the height).
pub const WHOLE_EARTH_KM: f64 = 16_000.0;
/// The highest latitude the camera's point reaches (north stays up).
pub const MAX_LAT: f64 = 85.0;
/// How much of the view a framed area fills at most (the margin).
pub const FRAME_FILL: f64 = 0.8;

/// The globe's viewport in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    pub width: f64,
    pub height: f64,
}

impl Viewport {
    pub fn new(width: f64, height: f64) -> Self {
        Self {
            width: width.max(1.0),
            height: height.max(1.0),
        }
    }

    pub fn aspect(&self) -> f64 {
        self.width / self.height
    }
}

/// Where the camera is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlobeCamera {
    pub lat: f64,
    pub lon: f64,
    pub altitude_km: f64,
}

impl Default for GlobeCamera {
    /// Europe and Africa, the whole Earth in view.
    fn default() -> Self {
        Self {
            lat: 30.0,
            lon: 10.0,
            altitude_km: WHOLE_EARTH_KM,
        }
    }
}

fn tan_half_fov_y() -> f64 {
    (FOV_Y_DEG.to_radians() / 2.0).tan()
}

/// Wraps a longitude into −180 … 180.
pub fn wrap_lon(lon: f64) -> f64 {
    let l = (lon + 180.0).rem_euclid(360.0) - 180.0;
    if l == -180.0 && lon > 0.0 { 180.0 } else { l }
}

impl GlobeCamera {
    pub fn new(lat: f64, lon: f64, altitude_km: f64) -> Self {
        let mut c = Self {
            lat,
            lon,
            altitude_km,
        };
        c.clamp();
        c
    }

    fn clamp(&mut self) {
        self.lat = self.lat.clamp(-MAX_LAT, MAX_LAT);
        self.lon = wrap_lon(self.lon);
        self.altitude_km = self.altitude_km.clamp(MIN_ALTITUDE_KM, MAX_ALTITUDE_KM);
    }

    /// The camera's position.
    pub fn eye(&self) -> [f64; 3] {
        scale(unit(self.lat, self.lon), EARTH_RADIUS_KM + self.altitude_km)
    }

    /// (right = east, up = north, forward = down to the centre).
    pub fn basis(&self) -> ([f64; 3], [f64; 3], [f64; 3]) {
        let (p, l) = (self.lat.to_radians(), self.lon.to_radians());
        let east = [l.cos(), 0.0, -l.sin()];
        let north = [-p.sin() * l.sin(), p.cos(), -p.sin() * l.cos()];
        (east, north, scale(unit(self.lat, self.lon), -1.0))
    }

    /// The ray through a pixel (unit direction from the eye).
    pub fn ray(&self, vp: Viewport, px: f64, py: f64) -> [f64; 3] {
        let (r, u, f) = self.basis();
        let t = tan_half_fov_y();
        let nx = (2.0 * px / vp.width - 1.0) * t * vp.aspect();
        let ny = (1.0 - 2.0 * py / vp.height) * t;
        normalize(add(f, add(scale(r, nx), scale(u, ny))))
    }

    /// The point of the Earth under a pixel (lat, lon), or `None` in space.
    pub fn pick(&self, vp: Viewport, px: f64, py: f64) -> Option<(f64, f64)> {
        let o = self.eye();
        let d = self.ray(vp, px, py);
        // |o + t d|² = R²
        let b = dot(o, d);
        let c = dot(o, o) - EARTH_RADIUS_KM * EARTH_RADIUS_KM;
        let disc = b * b - c;
        if disc < 0.0 {
            return None;
        }
        let t = -b - disc.sqrt();
        if t <= 0.0 {
            return None;
        }
        Some(lat_lon(add(o, scale(d, t))))
    }

    /// A point in space on the screen (pixels), `None` behind the camera.
    pub fn project_point(&self, vp: Viewport, p: [f64; 3]) -> Option<[f64; 2]> {
        let (r, u, f) = self.basis();
        let d = sub(p, self.eye());
        let z = dot(d, f);
        if z <= 1e-9 {
            return None;
        }
        let t = tan_half_fov_y();
        let nx = dot(d, r) / (z * t * vp.aspect());
        let ny = dot(d, u) / (z * t);
        Some([(nx + 1.0) / 2.0 * vp.width, (1.0 - ny) / 2.0 * vp.height])
    }

    /// Whether a point of the surface faces the camera (not beyond the
    /// horizon).
    pub fn sees(&self, lat: f64, lon: f64) -> bool {
        let p = unit(lat, lon);
        dot(p, self.eye()) > EARTH_RADIUS_KM
    }

    /// A point of the surface on the screen (pixels); `None` beyond the
    /// horizon (it may lie outside the viewport).
    pub fn project(&self, vp: Viewport, lat: f64, lon: f64) -> Option<[f64; 2]> {
        if !self.sees(lat, lon) {
            return None;
        }
        self.project_point(vp, scale(unit(lat, lon), EARTH_RADIUS_KM))
    }

    /// The ground the view's height spans below the camera (km): what
    /// decides which areas are shown and picked at this zoom.
    pub fn ground_span_km(&self, vp: Viewport) -> f64 {
        let _ = vp;
        (2.0 * self.altitude_km * tan_half_fov_y()).min(std::f64::consts::PI * EARTH_RADIUS_KM)
    }

    /// Kilometres of ground per pixel at the view's centre.
    pub fn km_per_px(&self, vp: Viewport) -> f64 {
        2.0 * self.altitude_km * tan_half_fov_y() / vp.height
    }

    /// Turns the globe by a drag of (dx, dy) pixels: the ground under the
    /// pointer follows it (at the centre), at most half a turn per view.
    pub fn drag(&mut self, vp: Viewport, dx: f64, dy: f64) {
        let deg_per_px = (self.km_per_px(vp) / EARTH_RADIUS_KM)
            .to_degrees()
            .min(180.0 / vp.height);
        let coslat = self.lat.to_radians().cos().max(0.1);
        self.lon -= dx * deg_per_px / coslat;
        self.lat += dy * deg_per_px;
        self.clamp();
    }

    /// Turns by a fraction of the view per second (keys, the stick):
    /// `x` east, `y` north, −1 … 1, `dt` seconds.
    pub fn turn(&mut self, vp: Viewport, x: f64, y: f64, dt: f64) {
        // Half the view's height per second at full deflection.
        let px = 0.5 * vp.height * dt;
        self.drag(vp, -x * px, y * px);
    }

    /// Zooms: `factor` < 1 comes closer.
    pub fn zoom(&mut self, factor: f64) {
        if factor.is_finite() && factor > 0.0 {
            self.altitude_km *= factor;
            self.clamp();
        }
    }

    /// The view that holds every point (lat, lon) within [`FRAME_FILL`] of
    /// the viewport, centred on them; the whole Earth for points spread
    /// over more than a hemisphere.
    pub fn frame(vp: Viewport, points: &[(f64, f64)]) -> Option<Self> {
        if points.is_empty() {
            return None;
        }
        let ps: Vec<[f64; 3]> = points.iter().map(|&(a, b)| unit(a, b)).collect();
        let mut c = normalize(ps.iter().fold([0.0; 3], |s, p| add(s, *p)));
        if c == [0.0; 3] {
            return Some(Self::default());
        }
        // Centre the extents (two rounds of gnomonic midpoints).
        for _ in 0..2 {
            let (lat, lon) = lat_lon(c);
            let probe = Self::new(lat, lon, 1.0);
            let (e, n, _) = probe.basis();
            let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
            for p in &ps {
                let z = dot(*p, c);
                if z <= 0.05 {
                    return Some(Self::new(lat, lon, WHOLE_EARTH_KM));
                }
                let (x, y) = (dot(*p, e) / z, dot(*p, n) / z);
                x0 = x0.min(x);
                x1 = x1.max(x);
                y0 = y0.min(y);
                y1 = y1.max(y);
            }
            c = normalize(add(
                c,
                add(scale(e, (x0 + x1) / 2.0), scale(n, (y0 + y1) / 2.0)),
            ));
        }
        let (lat, lon) = lat_lon(c);
        let probe = Self::new(lat, lon, 1.0);
        let (e, n, _) = probe.basis();
        let ty = tan_half_fov_y() * FRAME_FILL;
        let tx = ty * vp.aspect();
        let r = EARTH_RADIUS_KM;
        // A point p seen from D·c: |R p·e| / (D − R p·c) ≤ tx (and y).
        let mut d: f64 = r;
        for p in &ps {
            let z = r * dot(*p, c);
            d = d.max(z + r * dot(*p, e).abs() / tx);
            d = d.max(z + r * dot(*p, n).abs() / ty);
        }
        Some(Self::new(lat, lon, d - r))
    }

    /// The camera's near plane for this altitude (km).
    pub fn near_km(&self) -> f64 {
        (self.altitude_km * 0.05).max(0.05)
    }
}

/// The camera's flight to a new view: along the great circle, the
/// altitude eased in log scale and lifted on long flights so both ends
/// are seen (spec 4.7.4: "the camera flying to frame it").
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flight {
    pub from: GlobeCamera,
    pub to: GlobeCamera,
    pub elapsed: f64,
    pub duration: f64,
    lift_km: f64,
}

impl Flight {
    pub fn new(from: GlobeCamera, to: GlobeCamera) -> Self {
        let angle = super::geo::angle(unit(from.lat, from.lon), unit(to.lat, to.lon));
        let ground = angle * EARTH_RADIUS_KM;
        // On the way the camera rises to see about the distance flown.
        let mid = (from.altitude_km.ln() + to.altitude_km.ln()) / 2.0;
        let lift_km = (ground * 1.2 - mid.exp()).clamp(0.0, WHOLE_EARTH_KM);
        let zoom = (from.altitude_km / to.altitude_km).ln().abs();
        let duration = (0.8 + 0.35 * zoom.min(4.0) + 0.6 * angle.min(1.5)).min(2.5);
        Self {
            from,
            to,
            elapsed: 0.0,
            duration,
            lift_km,
        }
    }

    /// The camera `dt` seconds later, and whether the flight is over.
    pub fn step(&mut self, dt: f64) -> (GlobeCamera, bool) {
        self.elapsed = (self.elapsed + dt.max(0.0)).min(self.duration);
        let t = self.elapsed / self.duration;
        let done = self.elapsed >= self.duration;
        (self.at(t), done)
    }

    /// The camera at `t` 0 … 1 of the flight.
    pub fn at(&self, t: f64) -> GlobeCamera {
        let s = t * t * (3.0 - 2.0 * t);
        let p = slerp(
            unit(self.from.lat, self.from.lon),
            unit(self.to.lat, self.to.lon),
            s,
        );
        let (lat, lon) = lat_lon(p);
        let alt = (self.from.altitude_km.ln() * (1.0 - s) + self.to.altitude_km.ln() * s).exp()
            + self.lift_km * (std::f64::consts::PI * s).sin();
        if t >= 1.0 {
            return self.to;
        }
        GlobeCamera::new(lat, lon, alt)
    }
}

/// The camera's right vector by the cross product (checks
/// [`GlobeCamera::basis`]).
#[cfg(test)]
pub(crate) fn right_by_cross(c: &GlobeCamera) -> [f64; 3] {
    let (_, n, f) = c.basis();
    super::geo::cross(n, scale(f, -1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VP: Viewport = Viewport {
        width: 1280.0,
        height: 720.0,
    };

    #[test]
    fn basis_is_right_handed_east_north() {
        for c in [
            GlobeCamera::new(0.0, 0.0, 100.0),
            GlobeCamera::new(48.0, 8.0, 100.0),
            GlobeCamera::new(-30.0, -120.0, 100.0),
        ] {
            let (r, u, f) = c.basis();
            let rc = right_by_cross(&c);
            for i in 0..3 {
                assert!((r[i] - rc[i]).abs() < 1e-12);
            }
            assert!(dot(r, u).abs() < 1e-12 && dot(u, f).abs() < 1e-12);
        }
        let c = GlobeCamera::new(0.0, 0.0, 1000.0);
        // East is to the right of the centre.
        let east = c.project(VP, 0.0, 1.0).unwrap();
        assert!(east[0] > 640.0 && (east[1] - 360.0).abs() < 1e-6);
        let north = c.project(VP, 1.0, 0.0).unwrap();
        assert!(north[1] < 360.0);
    }

    #[test]
    fn pick_inverts_project() {
        let c = GlobeCamera::new(48.5, 8.3, 300.0);
        for (lat, lon) in [(48.5, 8.3), (48.9, 8.0), (48.0, 9.1)] {
            let px = c.project(VP, lat, lon).unwrap();
            let (a, b) = c.pick(VP, px[0], px[1]).unwrap();
            assert!((a - lat).abs() < 1e-7 && (b - lon).abs() < 1e-7, "{a} {b}");
        }
        // The centre pixel is the camera's point; a corner of a far view
        // is space.
        let (a, b) = c.pick(VP, 640.0, 360.0).unwrap();
        assert!((a - 48.5).abs() < 1e-9 && (b - 8.3).abs() < 1e-9);
        let far = GlobeCamera::new(0.0, 0.0, 30_000.0);
        assert!(far.pick(VP, 1.0, 1.0).is_none());
    }

    #[test]
    fn far_side_is_not_projected() {
        let c = GlobeCamera::new(0.0, 0.0, 5000.0);
        assert!(c.project(VP, 0.0, 180.0).is_none());
        assert!(c.project(VP, 0.0, 95.0).is_none());
        assert!(c.project(VP, 0.0, 45.0).is_some());
    }

    #[test]
    fn framing_holds_the_points_with_a_margin() {
        // A district (about 40 × 50 km) and a country-sized box.
        for pts in [
            vec![
                (48.6, 8.0),
                (48.9, 8.0),
                (48.9, 8.5),
                (48.6, 8.5),
                (48.75, 8.25),
            ],
            vec![(47.3, 5.9), (55.0, 5.9), (55.0, 15.0), (47.3, 15.0)],
        ] {
            let c = GlobeCamera::frame(VP, &pts).unwrap();
            let mut most: f64 = 0.0;
            for &(a, b) in &pts {
                let p = c.project(VP, a, b).expect("visible");
                let nx = (p[0] / VP.width * 2.0 - 1.0).abs();
                let ny = (p[1] / VP.height * 2.0 - 1.0).abs();
                assert!(
                    nx <= FRAME_FILL + 1e-6 && ny <= FRAME_FILL + 1e-6,
                    "{nx} {ny}"
                );
                most = most.max(nx).max(ny);
            }
            assert!(most > FRAME_FILL - 0.05, "fills the view: {most}");
        }
        // Points around the Earth: the whole Earth.
        let c = GlobeCamera::frame(VP, &[(0.0, 0.0), (0.0, 120.0), (0.0, -120.0)]).unwrap();
        assert!(c.altitude_km >= WHOLE_EARTH_KM - 1.0);
    }

    #[test]
    fn drag_and_zoom_move_the_view() {
        let mut c = GlobeCamera::new(48.0, 8.0, 500.0);
        let before = c.pick(VP, 700.0, 360.0).unwrap();
        c.drag(VP, 60.0, 0.0);
        // The ground that was under x = 700 is now under x = 760.
        let after = c.pick(VP, 760.0, 360.0).unwrap();
        assert!((before.1 - after.1).abs() < 0.02, "{before:?} {after:?}");
        c.zoom(0.5);
        assert!((c.altitude_km - 250.0).abs() < 1e-9);
        c.zoom(1e-9);
        assert_eq!(c.altitude_km, MIN_ALTITUDE_KM);
        // Close enough to pick a street (spec 3.2.1 *Start point on the
        // globe*): about 2 km of ground in the view, a few metres a pixel.
        assert!(c.ground_span_km(VP) < 2.5, "{}", c.ground_span_km(VP));
        assert!(c.km_per_px(VP) < 0.004);
        // From the whole Earth to there by wheel notches, smoothly: each
        // notch the same factor, about 60 of them.
        let mut w = GlobeCamera::new(48.0, 8.0, MAX_ALTITUDE_KM);
        let mut notches = 0;
        while w.altitude_km > MIN_ALTITUDE_KM {
            let before = w.altitude_km;
            w.zoom(super::super::WHEEL_ZOOM);
            assert!(w.altitude_km / before >= super::super::WHEEL_ZOOM - 1e-12);
            notches += 1;
        }
        assert!((40..=70).contains(&notches), "{notches}");
        c.lat = 84.0;
        c.altitude_km = 12.0; // the drag is in pixels: far enough at 12 km
        c.drag(VP, 0.0, 10_000.0);
        assert_eq!(c.lat, MAX_LAT);
        let mut w = GlobeCamera::new(0.0, 179.9, 100.0);
        w.turn(VP, 1.0, 0.0, 1.0);
        assert!(w.lon < 0.0, "wraps the date line: {}", w.lon);
    }

    #[test]
    fn flight_ends_on_target_and_rises_between() {
        let from = GlobeCamera::default();
        let to = GlobeCamera::new(48.8, 8.2, 120.0);
        let mut f = Flight::new(from, to);
        assert!(f.duration > 0.8 && f.duration <= 2.5);
        let mid = f.at(0.5);
        assert!(mid.altitude_km > to.altitude_km);
        let mut last = f.step(0.0).0;
        let mut done = false;
        for _ in 0..200 {
            let (c, d) = f.step(1.0 / 60.0);
            assert!((c.lat - last.lat).abs() < 5.0);
            last = c;
            done = d;
            if d {
                break;
            }
        }
        assert!(done);
        assert_eq!(last, to);
    }
}
