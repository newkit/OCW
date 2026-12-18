use crate::surface::Surface;
use std::f64::consts::TAU;

/// A sampled point on a route.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoutePoint {
    /// Position of the road centerline in local metres (`x`, `y` = up, `z`).
    pub position: [f64; 3],
    /// Horizontal unit vector pointing in the direction of travel (`x`, `z`).
    pub direction: [f64; 2],
    /// Gradient as rise over run (0.05 = 5 %).
    pub grade: f64,
}

impl RoutePoint {
    /// Horizontal unit vector pointing to the rider's right (`x`, `z`).
    pub fn right(&self) -> [f64; 2] {
        // With y up, rotating the forward vector by -90° around y gives "right".
        [-self.direction[1], self.direction[0]]
    }

    /// Centerline position shifted sideways by `lateral_offset` metres (positive = right).
    pub fn offset_position(&self, lateral_offset: f64) -> [f64; 3] {
        let r = self.right();
        [
            self.position[0] + r[0] * lateral_offset,
            self.position[1],
            self.position[2] + r[1] * lateral_offset,
        ]
    }
}

/// A rideable path: a polyline with cumulative distance, sampled densely.
///
/// Riders move along a route in 1D (distance from the start, spec §5.2); this
/// type turns that distance back into a 3D position, direction and gradient.
#[derive(Debug, Clone)]
pub struct Route {
    id: String,
    name: String,
    points: Vec<[f64; 3]>,
    /// Cumulative horizontal distance at each point; `cumulative[0] == 0`.
    cumulative: Vec<f64>,
    /// Direction at each point: the mean of the adjacent segments' directions.
    /// `sample` interpolates between these, so the heading turns smoothly
    /// instead of jumping at every point.
    vertex_direction: Vec<[f64; 2]>,
    /// Gradient at each point, the mean of the adjacent segments' gradients.
    vertex_grade: Vec<f64>,
    is_loop: bool,
    road_width_m: f64,
    /// Stretches (from, to metres) with another surface than asphalt.
    surfaces: Vec<(f64, f64, Surface)>,
    /// The projection of the local metres, if the route is on real roads
    /// (route files, packages); for the virtual GPS track (spec §2.8) and
    /// the sun's place.
    geo: Option<crate::geo::Projection>,
}

/// Errors when constructing a route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteError {
    /// A route needs at least two distinct points.
    TooFewPoints,
}

impl std::fmt::Display for RouteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RouteError::TooFewPoints => write!(f, "a route needs at least two distinct points"),
        }
    }
}

impl std::error::Error for RouteError {}

impl Route {
    /// Builds a route from centerline points. For a loop, the last point is
    /// connected back to the first one.
    pub fn from_points(
        id: impl Into<String>,
        name: impl Into<String>,
        mut points: Vec<[f64; 3]>,
        is_loop: bool,
        road_width_m: f64,
    ) -> Result<Self, RouteError> {
        if is_loop && points.len() > 1 {
            points.push(points[0]);
        }
        let mut cumulative = Vec::with_capacity(points.len());
        let mut total = 0.0;
        for (i, p) in points.iter().enumerate() {
            if i > 0 {
                total += horizontal_distance(&points[i - 1], p);
            }
            cumulative.push(total);
        }
        if points.len() < 2 || total <= 0.0 {
            return Err(RouteError::TooFewPoints);
        }
        let (vertex_direction, vertex_grade) = vertex_attributes(&points, is_loop);
        Ok(Self {
            id: id.into(),
            name: name.into(),
            points,
            cumulative,
            vertex_direction,
            vertex_grade,
            is_loop,
            road_width_m,
            surfaces: Vec::new(),
            geo: None,
        })
    }

    /// The same route with these surface stretches (from, to metres along
    /// the route); everything else is asphalt.
    pub fn with_surfaces(mut self, surfaces: Vec<(f64, f64, Surface)>) -> Self {
        self.surfaces = surfaces;
        self
    }

    /// The same route placed on the globe with the local rule: `origin`
    /// (lat, lon) is the projection centre of its local metres.
    pub fn with_geo_origin(self, origin: (f64, f64)) -> Self {
        self.with_projection(crate::geo::Projection::local(origin.0, origin.1))
    }

    /// The same route placed on the globe by `projection` (a package's,
    /// spec 4.7.3 KP).
    pub fn with_projection(mut self, projection: crate::geo::Projection) -> Self {
        self.geo = Some(projection);
        self
    }

    /// The same route with the projection of `other` (none if it has none).
    pub fn with_geo_of(mut self, other: &Route) -> Self {
        self.geo = other.geo;
        self
    }

    /// The same route moved by a rigid `frame` (the ride frame's rebase at
    /// a zone seam, spec 4.7.5 W1): points mapped, directions turned,
    /// distances and grades kept; placed on the globe by `projection`
    /// (the new metres'; `None` keeps the old one).
    pub fn mapped(
        &self,
        frame: &crate::world_set::Frame,
        projection: Option<crate::geo::Projection>,
    ) -> Self {
        let mut out = self.clone();
        for p in &mut out.points {
            *p = frame.apply3(*p);
        }
        for d in &mut out.vertex_direction {
            *d = frame.turn(*d);
        }
        if projection.is_some() {
            out.geo = projection;
        }
        out
    }

    /// (lat, lon) of the local metres' origin of a route on real roads:
    /// the place of the sun and the time zone.
    pub fn geo_origin(&self) -> Option<(f64, f64)> {
        self.geo.map(|p| p.origin())
    }

    /// The projection of the local metres of a route on real roads.
    pub fn geo_projection(&self) -> Option<crate::geo::Projection> {
        self.geo
    }

    /// Latitude and longitude (degrees) of a local position (x east, z
    /// south), if the route is placed on the globe.
    pub fn lat_lon(&self, x: f64, z: f64) -> Option<(f64, f64)> {
        Some(self.geo?.unproject([x, z]))
    }

    /// Surface stretches other than asphalt.
    pub fn surfaces(&self) -> &[(f64, f64, Surface)] {
        &self.surfaces
    }

    /// The road surface at `distance` (asphalt unless a stretch says otherwise).
    pub fn surface_at(&self, distance: f64) -> Surface {
        let d = self.normalize_distance(distance);
        self.surfaces
            .iter()
            .find(|(a, b, _)| d >= *a && d < *b)
            .map_or(Surface::Asphalt, |s| s.2)
    }

    /// Signed horizontal curvature at `distance` (1/m, positive = turning
    /// right), averaged over ±8 m so the corners of the polyline do not jerk.
    pub fn curvature(&self, distance: f64) -> f64 {
        const WINDOW_M: i32 = 8;
        let (mut turn, mut weight) = (0.0, 0.0);
        for j in -WINDOW_M..WINDOW_M {
            let a = self.sample(distance + f64::from(j)).direction;
            let b = self.sample(distance + f64::from(j + 1)).direction;
            // x east, z south: east -> south (right) is a positive cross product.
            let angle = (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1]);
            let w = 1.0 - (f64::from(j) + 0.5).abs() / f64::from(WINDOW_M);
            turn += angle * w;
            weight += w;
        }
        turn / weight
    }

    /// The Phase 1 test route: a rolling ~4 km loop with one climb of about
    /// 30 m, sampled every ~5 m like real roads will be (spec §4.3).
    pub fn test_loop() -> Self {
        const SAMPLES: usize = 900;
        let points = (0..SAMPLES)
            .map(|i| {
                let t = i as f64 / SAMPLES as f64 * TAU;
                let x = 650.0 * t.cos() + 120.0 * (3.0 * t).cos();
                let z = 520.0 * t.sin() + 90.0 * (2.0 * t).sin();
                let y = 15.0 * (1.0 - t.cos()) + 4.0 * (3.0 * t).sin();
                [x, y, z]
            })
            .collect();
        Self::from_points("test-loop", "Test Loop", points, true, 7.0).expect("test loop is valid")
    }

    /// A hilly test loop for trying trainer resistance: the same ~3.9 km
    /// shape as [`Route::test_loop`], with climbs and descents of changing
    /// length and steepness (about −10 % … +12 %, ~100 m climbing per lap).
    /// The elevation is a function of the distance along the road, so the
    /// gradients do not depend on how tight the curves are.
    pub fn test_hills() -> Self {
        const SAMPLES: usize = 900;
        // (amplitude m, waves per lap, phase)
        const WAVES: [(f64, f64, f64); 4] = [
            (17.0, 2.0, 0.3),
            (7.0, 4.0, 1.2),
            (3.3, 7.0, 2.0),
            (1.0, 13.0, 0.5),
        ];
        let flat: Vec<[f64; 3]> = (0..SAMPLES)
            .map(|i| {
                let t = i as f64 / SAMPLES as f64 * TAU;
                [
                    650.0 * t.cos() + 120.0 * (3.0 * t).cos(),
                    0.0,
                    520.0 * t.sin() + 90.0 * (2.0 * t).sin(),
                ]
            })
            .collect();
        let shape = Self::from_points("tmp", "tmp", flat.clone(), true, 7.0).expect("valid");
        let length = shape.length();
        let points = flat
            .iter()
            .zip(&shape.cumulative)
            .map(|(p, s)| {
                let u = s / length * TAU;
                let y: f64 = WAVES.iter().map(|(a, k, ph)| a * (k * u + ph).sin()).sum();
                [p[0], y + 30.0, p[2]]
            })
            .collect();
        Self::from_points("test-hills", "Test Hills", points, true, 7.0)
            .expect("test hills are valid")
            // A gravel stretch on the second climb, to feel the surface.
            .with_surfaces(vec![(1500.0, 2100.0, Surface::Gravel)])
    }

    /// Stable identifier of the route.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Display name of the route.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Total horizontal length in metres.
    pub fn length(&self) -> f64 {
        *self.cumulative.last().expect("route has points")
    }

    /// Whether the route is a closed loop.
    pub fn is_loop(&self) -> bool {
        self.is_loop
    }

    /// Road width in metres.
    pub fn road_width_m(&self) -> f64 {
        self.road_width_m
    }

    /// Centerline points (for a loop, the first point is repeated at the end).
    pub fn points(&self) -> &[[f64; 3]] {
        &self.points
    }

    /// Maps any distance to a distance on the route: wraps for loops, clamps otherwise.
    pub fn normalize_distance(&self, distance: f64) -> f64 {
        let len = self.length();
        if self.is_loop {
            distance.rem_euclid(len)
        } else {
            distance.clamp(0.0, len)
        }
    }

    /// Samples the route at `distance` metres from the start.
    pub fn sample(&self, distance: f64) -> RoutePoint {
        let d = self.normalize_distance(distance);
        // Index of the segment containing d.
        let i = match self
            .cumulative
            .binary_search_by(|c| c.partial_cmp(&d).expect("distances are finite"))
        {
            Ok(i) => i.min(self.points.len() - 2),
            Err(i) => i.saturating_sub(1).min(self.points.len() - 2),
        };
        let (a, b) = (self.points[i], self.points[i + 1]);
        let seg_len = self.cumulative[i + 1] - self.cumulative[i];
        let t = if seg_len > 0.0 {
            (d - self.cumulative[i]) / seg_len
        } else {
            0.0
        };
        let position = [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
        ];
        let (da, db) = (self.vertex_direction[i], self.vertex_direction[i + 1]);
        let direction =
            normalize([da[0] + (db[0] - da[0]) * t, da[1] + (db[1] - da[1]) * t]).unwrap_or(da);
        let grade = self.vertex_grade[i] + (self.vertex_grade[i + 1] - self.vertex_grade[i]) * t;
        RoutePoint {
            position,
            direction,
            grade,
        }
    }

    /// Total climbing in metres (sum of positive elevation changes).
    pub fn elevation_gain(&self) -> f64 {
        self.points
            .windows(2)
            .map(|w| (w[1][1] - w[0][1]).max(0.0))
            .sum()
    }
}

fn horizontal_distance(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
    (dx * dx + dz * dz).sqrt()
}

fn normalize(v: [f64; 2]) -> Option<[f64; 2]> {
    let len = (v[0] * v[0] + v[1] * v[1]).sqrt();
    (len > 1e-12).then(|| [v[0] / len, v[1] / len])
}

/// Per-point direction and gradient, averaged over the adjacent segments
/// (wrapping around for loops, whose last point repeats the first).
fn vertex_attributes(points: &[[f64; 3]], is_loop: bool) -> (Vec<[f64; 2]>, Vec<f64>) {
    let segments: Vec<([f64; 2], f64)> = points
        .windows(2)
        .map(|w| {
            let (dx, dz) = (w[1][0] - w[0][0], w[1][2] - w[0][2]);
            let horiz = (dx * dx + dz * dz).sqrt();
            match normalize([dx, dz]) {
                Some(dir) => (dir, (w[1][1] - w[0][1]) / horiz),
                None => ([0.0, 0.0], 0.0), // duplicate point: ignored below
            }
        })
        .collect();
    let n = segments.len();
    let mut directions = Vec::with_capacity(n + 1);
    let mut grades = Vec::with_capacity(n + 1);
    for v in 0..=n {
        let before = if v > 0 {
            Some(v - 1)
        } else if is_loop {
            Some(n - 1)
        } else {
            None
        };
        let after = if v < n {
            Some(v)
        } else if is_loop {
            Some(0)
        } else {
            None
        };
        let adjacent: Vec<&([f64; 2], f64)> = [before, after]
            .into_iter()
            .flatten()
            .map(|s| &segments[s])
            .filter(|(d, _)| *d != [0.0, 0.0])
            .collect();
        let sum = adjacent
            .iter()
            .fold([0.0, 0.0], |acc, (d, _)| [acc[0] + d[0], acc[1] + d[1]]);
        // A U-turn cancels out: fall back to the incoming direction.
        let dir = normalize(sum).unwrap_or(adjacent.first().map_or([1.0, 0.0], |s| s.0));
        directions.push(dir);
        grades.push(if adjacent.is_empty() {
            0.0
        } else {
            adjacent.iter().map(|s| s.1).sum::<f64>() / adjacent.len() as f64
        });
    }
    (directions, grades)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lat_lon_needs_a_geo_origin() {
        let r = Route::test_loop();
        assert_eq!(r.geo_origin(), None);
        assert_eq!(r.lat_lon(0.0, 0.0), None);
        let r = r.with_geo_origin((47.15, 9.55));
        assert_eq!(r.lat_lon(0.0, 0.0), Some((47.15, 9.55)));
        // North is -z.
        let (lat, lon) = r.lat_lon(0.0, -1000.0).unwrap();
        assert!(lat > 47.15 && (lon - 9.55).abs() < 1e-12);
    }

    #[test]
    fn lat_lon_with_a_utm_projection() {
        let p = crate::geo::Projection::utm_around(47.92, 7.96);
        let r = Route::test_loop().with_projection(p);
        assert_eq!(r.geo_projection(), Some(p));
        assert_eq!(r.geo_origin(), Some(p.origin()));
        let (lat, lon) = r.lat_lon(500.0, -700.0).unwrap();
        let back = p.project(lat, lon);
        assert!((back[0] - 500.0).abs() < 1e-6 && (back[1] + 700.0).abs() < 1e-6);
        // A placeholder route keeps it.
        let other = Route::test_hills().with_geo_of(&r);
        assert_eq!(other.geo_projection(), Some(p));
    }

    #[test]
    fn curvature_and_surfaces_along_the_route() {
        // Circle of radius 40 m, clockwise seen from above (x east, z south).
        let pts: Vec<[f64; 3]> = (0..100)
            .map(|i| {
                let a = f64::from(i) / 100.0 * TAU;
                [40.0 * a.sin(), 0.0, 40.0 - 40.0 * a.cos()]
            })
            .collect();
        let r = Route::from_points("c", "C", pts, true, 6.0).unwrap();
        assert!(
            (r.curvature(50.0) - 1.0 / 40.0).abs() < 0.001,
            "{}",
            r.curvature(50.0)
        );
        assert!(straight().curvature(50.0).abs() < 1e-12);
        let r = r.with_surfaces(vec![(20.0, 60.0, Surface::Gravel)]);
        assert_eq!(r.surface_at(10.0), Surface::Asphalt);
        assert_eq!(r.surface_at(30.0), Surface::Gravel);
        // On a loop, the second lap has the same surfaces.
        assert_eq!(r.surface_at(30.0 + r.length()), Surface::Gravel);
    }

    fn straight() -> Route {
        Route::from_points(
            "s",
            "Straight",
            vec![[0.0, 0.0, 0.0], [100.0, 5.0, 0.0]],
            false,
            6.0,
        )
        .unwrap()
    }

    #[test]
    fn straight_route_sampling() {
        let r = straight();
        assert_eq!(r.length(), 100.0);
        let p = r.sample(50.0);
        assert!((p.position[0] - 50.0).abs() < 1e-9);
        assert!((p.position[1] - 2.5).abs() < 1e-9);
        assert!((p.grade - 0.05).abs() < 1e-9);
        assert_eq!(p.direction, [1.0, 0.0]);
    }

    #[test]
    fn open_route_clamps() {
        let r = straight();
        assert_eq!(r.sample(-10.0).position, [0.0, 0.0, 0.0]);
        assert_eq!(r.sample(500.0).position, [100.0, 5.0, 0.0]);
    }

    #[test]
    fn right_vector_points_right() {
        // Travelling +x (east) with y up and z south, the right-hand side is +z (south).
        let p = straight().sample(10.0);
        assert_eq!(p.right(), [-0.0, 1.0]);
        assert_eq!(p.offset_position(2.0)[2], 2.0);
    }

    #[test]
    fn test_loop_properties() {
        let r = Route::test_loop();
        assert!(r.is_loop());
        assert!(
            (3500.0..4500.0).contains(&r.length()),
            "length {}",
            r.length()
        );
        // Wraps around.
        let a = r.sample(10.0).position;
        let b = r.sample(10.0 + r.length()).position;
        for k in 0..3 {
            assert!((a[k] - b[k]).abs() < 1e-6);
        }
        // Rolling, but rideable.
        let max_grade = (0..1000)
            .map(|i| r.sample(i as f64 * r.length() / 1000.0).grade.abs())
            .fold(0.0, f64::max);
        assert!(max_grade < 0.08, "max grade {max_grade}");
        assert!(r.elevation_gain() > 25.0);
    }

    #[test]
    fn too_few_points() {
        assert_eq!(
            Route::from_points("x", "x", vec![[0.0; 3]], false, 5.0).unwrap_err(),
            RouteError::TooFewPoints
        );
    }

    /// The heading and gradient change continuously along the route, so the
    /// rider and camera do not jerk at every route point.
    #[test]
    fn direction_and_grade_are_continuous() {
        let r = Route::test_loop();
        let step = 0.05;
        let (mut max_turn, mut max_grade_step) = (0.0f64, 0.0f64);
        let mut prev = r.sample(0.0);
        let mut d = step;
        // Include the loop seam.
        while d <= r.length() + 50.0 {
            let p = r.sample(d);
            let cross = prev.direction[0] * p.direction[1] - prev.direction[1] * p.direction[0];
            let dot = prev.direction[0] * p.direction[0] + prev.direction[1] * p.direction[1];
            max_turn = max_turn.max(cross.atan2(dot).abs().to_degrees());
            max_grade_step = max_grade_step.max((p.grade - prev.grade).abs());
            prev = p;
            d += step;
        }
        // Was up to 2 degrees in one step with per-segment directions.
        assert!(max_turn < 0.05, "turn of {max_turn:.3} deg in {step} m");
        assert!(max_grade_step < 0.001, "grade step {max_grade_step}");
    }

    #[test]
    fn vertex_direction_is_the_mean_of_both_segments() {
        // A 90-degree corner: east, then south.
        let r = Route::from_points(
            "c",
            "Corner",
            vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 1.0, 10.0]],
            false,
            6.0,
        )
        .unwrap();
        let s = std::f64::consts::FRAC_1_SQRT_2;
        let at_corner = r.sample(10.0).direction;
        assert!((at_corner[0] - s).abs() < 1e-9 && (at_corner[1] - s).abs() < 1e-9);
        // Ends keep their segment's direction and gradient.
        assert_eq!(r.sample(0.0).direction, [1.0, 0.0]);
        assert_eq!(r.sample(20.0).direction, [0.0, 1.0]);
        assert!((r.sample(20.0).grade - 0.1).abs() < 1e-9);
        assert!((r.sample(10.0).grade - 0.05).abs() < 1e-9);
    }

    #[test]
    fn u_turn_does_not_produce_nan() {
        let r = Route::from_points(
            "u",
            "U-turn",
            vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
            false,
            6.0,
        )
        .unwrap();
        let p = r.sample(10.0);
        assert!(p.direction[0].is_finite() && p.direction[1].is_finite());
        assert!((p.direction[0].hypot(p.direction[1]) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn test_hills_are_steep_but_rideable() {
        let r = Route::test_hills();
        assert!(r.is_loop());
        let (mut max, mut min, mut steep) = (0.0f64, 0.0f64, 0usize);
        let n = 2000;
        for i in 0..n {
            let g = r.sample(i as f64 * r.length() / n as f64).grade;
            max = max.max(g);
            min = min.min(g);
            if g > 0.06 {
                steep += 1;
            }
        }
        assert!((0.10..0.14).contains(&max), "max {max}");
        assert!((-0.13..-0.08).contains(&min), "min {min}");
        // A good part of the lap is steeper than 6 %.
        assert!(steep as f64 / n as f64 > 0.1, "{steep}");
        assert!(r.elevation_gain() > 80.0, "{}", r.elevation_gain());
    }
}
