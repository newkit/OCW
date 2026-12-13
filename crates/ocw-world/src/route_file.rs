//! Route file (`ocw-route 1`): a ridable route with its elevation and the
//! terrain around it, written by `world-builder route`. A first, minimal
//! world-package format (spec §4.7): plain text, one route, one grid.
//!
//! ```text
//! ocw-route 1
//! name Vaduz - Malbun
//! origin 47.15 9.55          # projection centre (lat, lon) of the local metres
//! projection utm 32N 412000 5309000  # optional (spec 4.7.3 KP): UTM zone and
//!                            # false origin E N of the local metres; without
//!                            # it the local rule around `origin`
//! width 6.5                  # road width in metres
//! points 2
//! 0.0 455.2 0.0              # x (east) y (up) z (south), metres
//! 5.0 455.4 -0.2
//! surface 120 480 gravel     # optional: stretch (from, to m) not asphalt
//! grid -100 -100 20 3 2      # origin x z, cell size, columns, rows
//! 450 451 452                # rows of heights, z increasing
//! 453 454 455
//! ```

/// Points of a route file made from a GPX lie at least this far apart (m).
pub const GPX_STEP_M: f64 = 5.0;
/// GPX heights of a route file are averaged over this much track before
/// and after each point (m).
pub const GPX_SMOOTH_M: f64 = 25.0;

/// Terrain heights on a regular grid (local metres, rows along +z).
#[derive(Debug, Clone, PartialEq)]
pub struct ElevationGrid {
    pub origin: [f64; 2],
    pub cell: f64,
    pub nx: usize,
    pub nz: usize,
    pub heights: Vec<f32>,
}

impl ElevationGrid {
    pub fn max(&self) -> [f64; 2] {
        [
            self.origin[0] + self.cell * (self.nx - 1) as f64,
            self.origin[1] + self.cell * (self.nz - 1) as f64,
        ]
    }

    /// Bilinear height; outside the grid the border values continue.
    pub fn sample(&self, x: f64, z: f64) -> f64 {
        let fx = ((x - self.origin[0]) / self.cell).clamp(0.0, (self.nx - 1) as f64);
        let fz = ((z - self.origin[1]) / self.cell).clamp(0.0, (self.nz - 1) as f64);
        let (i, k) = (
            (fx as usize).min(self.nx - 2),
            (fz as usize).min(self.nz - 2),
        );
        let (tx, tz) = (fx - i as f64, fz - k as f64);
        let h = |i: usize, k: usize| f64::from(self.heights[k * self.nx + i]);
        let top = h(i, k) * (1.0 - tx) + h(i + 1, k) * tx;
        let bottom = h(i, k + 1) * (1.0 - tx) + h(i + 1, k + 1) * tx;
        top * (1.0 - tz) + bottom * tz
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouteFile {
    pub name: String,
    pub origin: (f64, f64),
    /// The UTM frame of the local metres (`projection` line); `None` = the
    /// local rule around `origin`.
    pub projection: Option<crate::geo::UtmFrame>,
    pub width_m: f64,
    pub points: Vec<[f64; 3]>,
    /// Stretches (from, to metres) with a surface other than asphalt.
    pub surfaces: Vec<(f64, f64, crate::Surface)>,
    pub grid: Option<ElevationGrid>,
}

impl RouteFile {
    pub fn to_text(&self) -> String {
        let mut s = format!(
            "ocw-route 1\nname {}\norigin {} {}\nwidth {}\npoints {}\n",
            self.name.replace('\n', " "),
            self.origin.0,
            self.origin.1,
            self.width_m,
            self.points.len()
        );
        if let Some(u) = &self.projection {
            s = s.replacen(
                "\nwidth ",
                &format!(
                    "\nprojection utm {} {} {}\nwidth ",
                    u.zone.label(),
                    u.easting0,
                    u.northing0
                ),
                1,
            );
        }
        for p in &self.points {
            s.push_str(&format!("{:.2} {:.2} {:.2}\n", p[0], p[1], p[2]));
        }
        for (a, b, surface) in &self.surfaces {
            s.push_str(&format!("surface {a:.1} {b:.1} {}\n", surface.name()));
        }
        if let Some(g) = &self.grid {
            s.push_str(&format!(
                "grid {} {} {} {} {}\n",
                g.origin[0], g.origin[1], g.cell, g.nx, g.nz
            ));
            for row in g.heights.chunks(g.nx) {
                let line: Vec<String> = row.iter().map(|h| format!("{h:.1}")).collect();
                s.push_str(&line.join(" "));
                s.push('\n');
            }
        }
        s
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text
            .lines()
            .map(|l| l.split('#').next().unwrap_or("").trim())
            .filter(|l| !l.is_empty());
        if lines.next() != Some("ocw-route 1") {
            return Err("not an ocw-route 1 file".into());
        }
        let nums = |l: &str, n: usize| -> Result<Vec<f64>, String> {
            let v: Vec<f64> = l
                .split_whitespace()
                .map(|t| t.parse::<f64>().map_err(|e| format!("{t}: {e}")))
                .collect::<Result<_, _>>()?;
            if v.len() == n {
                Ok(v)
            } else {
                Err(format!("expected {n} numbers: {l}"))
            }
        };
        let mut f = RouteFile {
            name: String::new(),
            origin: (0.0, 0.0),
            projection: None,
            width_m: 6.0,
            points: Vec::new(),
            surfaces: Vec::new(),
            grid: None,
        };
        while let Some(line) = lines.next() {
            let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
            match key {
                "name" => f.name = rest.to_string(),
                "origin" => {
                    let v = nums(rest, 2)?;
                    f.origin = (v[0], v[1]);
                }
                "projection" => {
                    let t: Vec<&str> = rest.split_whitespace().collect();
                    let bad = || format!("projection utm ZONE EASTING NORTHING: {rest}");
                    if t.len() != 4 || t[0] != "utm" {
                        return Err(bad());
                    }
                    let zone = crate::geo::UtmZone::parse(t[1]).ok_or_else(bad)?;
                    let v = nums(&t[2..].join(" "), 2)?;
                    f.projection = Some(crate::geo::UtmFrame {
                        zone,
                        easting0: v[0],
                        northing0: v[1],
                    });
                }
                "width" => f.width_m = nums(rest, 1)?[0],
                "points" => {
                    let n = nums(rest, 1)?[0] as usize;
                    for _ in 0..n {
                        let v = nums(lines.next().ok_or("missing points")?, 3)?;
                        f.points.push([v[0], v[1], v[2]]);
                    }
                }
                "surface" => {
                    let mut it = rest.split_whitespace();
                    let mut num = || -> Result<f64, String> {
                        let t = it.next().ok_or("surface FROM TO NAME")?;
                        t.parse().map_err(|e| format!("{t}: {e}"))
                    };
                    let (a, b) = (num()?, num()?);
                    let name = rest
                        .split_whitespace()
                        .nth(2)
                        .ok_or("surface FROM TO NAME")?;
                    let surface = crate::Surface::parse(name)
                        .ok_or_else(|| format!("unknown surface: {name}"))?;
                    f.surfaces.push((a, b, surface));
                }
                "grid" => {
                    let v = nums(rest, 5)?;
                    let (nx, nz) = (v[3] as usize, v[4] as usize);
                    if nx < 2 || nz < 2 {
                        return Err("grid needs at least 2 × 2 cells".into());
                    }
                    let mut heights = Vec::with_capacity(nx * nz);
                    for _ in 0..nz {
                        let row = nums(lines.next().ok_or("missing grid rows")?, nx)?;
                        heights.extend(row.iter().map(|h| *h as f32));
                    }
                    f.grid = Some(ElevationGrid {
                        origin: [v[0], v[1]],
                        cell: v[2],
                        nx,
                        nz,
                        heights,
                    });
                }
                other => return Err(format!("unknown key: {other}")),
            }
        }
        if f.points.len() < 2 {
            return Err("a route needs at least two points".into());
        }
        Ok(f)
    }

    /// The ridable route: id and name are the file's name, not a loop,
    /// with the file's surfaces and geo origin. Every side that rides a
    /// route file (desktop, server, bot client) builds it this way, so the
    /// same file gives the same route (spec §6.2 course check).
    pub fn to_route(&self) -> Result<crate::Route, crate::RouteError> {
        Ok(crate::Route::from_points(
            self.name.clone(),
            self.name.clone(),
            self.points.clone(),
            false,
            self.width_m,
        )?
        .with_surfaces(self.surfaces.clone())
        .with_projection(self.geo_projection()))
    }

    /// A route file from a GPX track that lies outside every world (spec
    /// 2.2.1 *Off-road parts of a route*): its points around the track's
    /// first point (the local rule), the GPX heights (missing ones
    /// interpolated, none at all: flat at 0 m), thinned to points at least
    /// [`GPX_STEP_M`] apart, the heights smoothed over ±[`GPX_SMOOTH_M`]
    /// (GPS height noise); a 4 m wide road, no terrain grid.
    pub fn from_gpx(gpx: &crate::gpx::Gpx, name: &str) -> Result<Self, String> {
        let first = gpx.points.first().ok_or("the GPX has no points")?;
        let origin = (first.lat, first.lon);
        let proj = crate::geo::Projection::local(origin.0, origin.1);
        let mut pts: Vec<([f64; 2], Option<f64>)> = Vec::new();
        for p in &gpx.points {
            let q = proj.project(p.lat, p.lon);
            if pts
                .last()
                .is_none_or(|l| (l.0[0] - q[0]).hypot(l.0[1] - q[1]) >= GPX_STEP_M)
            {
                pts.push((q, p.ele));
            }
        }
        if pts.len() < 2 {
            return Err("the GPX track is shorter than a few metres".into());
        }
        let mut cum = vec![0.0];
        for w in pts.windows(2) {
            let d = (w[1].0[0] - w[0].0[0]).hypot(w[1].0[1] - w[0].0[1]);
            cum.push(cum.last().expect("not empty") + d);
        }
        let known: Vec<(f64, f64)> = pts
            .iter()
            .zip(&cum)
            .filter_map(|(p, &c)| p.1.map(|h| (c, h)))
            .collect();
        let raw: Vec<f64> = cum
            .iter()
            .map(|&c| {
                let i = known.partition_point(|k| k.0 <= c);
                match (i.checked_sub(1).map(|j| known[j]), known.get(i)) {
                    (Some(a), Some(b)) if b.0 > a.0 => a.1 + (b.1 - a.1) * (c - a.0) / (b.0 - a.0),
                    (Some(a), _) => a.1,
                    (None, Some(b)) => b.1,
                    (None, None) => 0.0,
                }
            })
            .collect();
        let (mut lo, mut hi) = (0, 0);
        let mut sum = 0.0;
        let heights: Vec<f64> = cum
            .iter()
            .map(|&c| {
                while hi < raw.len() && cum[hi] <= c + GPX_SMOOTH_M {
                    sum += raw[hi];
                    hi += 1;
                }
                while cum[lo] < c - GPX_SMOOTH_M {
                    sum -= raw[lo];
                    lo += 1;
                }
                sum / (hi - lo) as f64
            })
            .collect();
        Ok(Self {
            name: name.to_owned(),
            origin,
            projection: None,
            width_m: 4.0,
            points: pts
                .iter()
                .zip(heights)
                .map(|(p, h)| [p.0[0], h, p.0[1]])
                .collect(),
            surfaces: Vec::new(),
            grid: None,
        })
    }

    /// The route file of a ridden route (what a server without a world
    /// sends its clients, `Welcome.route_file_text`): its points, width,
    /// surfaces and projection, no terrain grid. A route without a
    /// projection is placed at (0, 0).
    pub fn of_route(route: &crate::Route) -> Self {
        let (origin, projection) = match route.geo_projection() {
            Some(crate::geo::Projection::Utm(u)) => (u.origin(), Some(u)),
            Some(p) => (p.origin(), None),
            None => ((0.0, 0.0), None),
        };
        Self {
            name: route.name().to_owned(),
            origin,
            projection,
            width_m: route.road_width_m(),
            points: route.points().to_vec(),
            surfaces: route.surfaces().to_vec(),
            grid: None,
        }
    }

    /// The projection of the file's metres.
    pub fn geo_projection(&self) -> crate::geo::Projection {
        match self.projection {
            Some(u) => crate::geo::Projection::Utm(u),
            None => crate::geo::Projection::local(self.origin.0, self.origin.1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> RouteFile {
        RouteFile {
            name: "Vaduz - Malbun".into(),
            origin: (47.15, 9.55),
            projection: None,
            width_m: 6.5,
            points: vec![[0.0, 455.2, 0.0], [5.0, 455.4, -0.2], [10.0, 456.0, -0.5]],
            surfaces: vec![(5.0, 10.0, crate::Surface::Gravel)],
            grid: Some(ElevationGrid {
                origin: [-100.0, -100.0],
                cell: 20.0,
                nx: 3,
                nz: 2,
                heights: vec![450.0, 451.0, 452.0, 453.0, 454.0, 455.0],
            }),
        }
    }

    #[test]
    fn builds_the_route_with_name_and_surfaces() {
        let r = file().to_route().unwrap();
        assert_eq!((r.id(), r.name()), ("Vaduz - Malbun", "Vaduz - Malbun"));
        assert!(!r.is_loop());
        assert!((r.length() - 10.0).abs() < 0.1, "{}", r.length());
        let one = RouteFile {
            points: vec![[0.0, 0.0, 0.0]],
            ..file()
        };
        assert!(one.to_route().is_err());
    }

    #[test]
    fn round_trip() {
        let f = file();
        let text = f.to_text();
        assert!(text.starts_with("ocw-route 1\nname Vaduz - Malbun\n"));
        assert_eq!(RouteFile::parse(&text).unwrap(), f);
    }

    #[test]
    fn a_utm_route_file_round_trips_and_places_its_route() {
        let p = crate::geo::Projection::utm_around(47.15, 9.55);
        let crate::geo::Projection::Utm(u) = p else {
            unreachable!()
        };
        let f = RouteFile {
            origin: p.origin(),
            projection: Some(u),
            ..file()
        };
        let text = f.to_text();
        assert!(text.contains("\nprojection utm 32N "), "{text}");
        assert_eq!(RouteFile::parse(&text).unwrap(), f);
        let r = f.to_route().unwrap();
        assert_eq!(r.geo_projection(), Some(p));
        // Older files: the local rule around the origin.
        assert_eq!(
            file().to_route().unwrap().geo_projection(),
            Some(crate::geo::Projection::local(47.15, 9.55))
        );
        assert!(RouteFile::parse("ocw-route 1\nprojection lambert 1 2 3\n").is_err());
    }

    #[test]
    fn a_gpx_outside_every_world_becomes_a_route_file() {
        use crate::gpx::{Gpx, GpxPoint};
        let proj = crate::geo::Projection::local(46.0, 7.0);
        let points: Vec<GpxPoint> = (0..=100)
            .map(|i| {
                let (lat, lon) = proj.unproject([f64::from(i) * 10.0, 0.0]);
                GpxPoint {
                    lat,
                    lon,
                    // A 5 % climb with a missing height in the middle.
                    ele: (i != 50).then_some(1000.0 + f64::from(i) * 0.5),
                }
            })
            .collect();
        let gpx = Gpx::parse(&Gpx::to_text("Cleo's col", &points)).unwrap();
        let f = RouteFile::from_gpx(&gpx, "Cleo's col").unwrap();
        assert_eq!(f.points.len(), 101);
        assert!(f.grid.is_none() && f.projection.is_none());
        assert!((f.origin.0 - 46.0).abs() < 1e-9);
        let r = f.to_route().unwrap();
        assert!((r.length() - 1000.0).abs() < 1.0, "{}", r.length());
        // The climb survives (smoothed at the ends), the gap is filled.
        let mid = f.points[50][1];
        assert!((mid - 1025.0).abs() < 0.5, "{mid}");
        assert!(f.points[100][1] > f.points[0][1] + 40.0);
        // It survives the text form (what a room's clients get).
        let back = RouteFile::parse(&f.to_text()).unwrap();
        assert_eq!(back.points.len(), f.points.len());
        // Without heights it is flat; too short is refused.
        let flat: Vec<GpxPoint> = points
            .iter()
            .map(|p| GpxPoint { ele: None, ..*p })
            .collect();
        let f = RouteFile::from_gpx(&Gpx::parse(&Gpx::to_text("f", &flat)).unwrap(), "f").unwrap();
        assert!(f.points.iter().all(|p| p[1] == 0.0));
        assert!(
            RouteFile::from_gpx(&Gpx::parse(&Gpx::to_text("s", &points[..1])).unwrap(), "s")
                .is_err()
        );
    }

    #[test]
    fn grid_sampling() {
        let g = file().grid.unwrap();
        assert_eq!(g.max(), [-60.0, -80.0]);
        assert_eq!(g.sample(-100.0, -100.0), 450.0);
        assert_eq!(g.sample(-80.0, -90.0), 452.5);
        // Outside: border continues.
        assert_eq!(g.sample(-1000.0, -100.0), 450.0);
        assert_eq!(g.sample(1000.0, 1000.0), 455.0);
    }

    #[test]
    fn errors() {
        assert!(RouteFile::parse("hello").is_err());
        assert!(RouteFile::parse("ocw-route 1\npoints 1\n0 0 0\n").is_err());
        assert!(RouteFile::parse("ocw-route 1\nbogus 3\n").is_err());
        assert!(RouteFile::parse("ocw-route 1\npoints 2\n0 0 0\n1 x 0\n").is_err());
        assert!(
            RouteFile::parse("ocw-route 1\npoints 2\n0 0 0\n1 0 0\ngrid 0 0 1 1 1\n0\n").is_err()
        );
        // Comments and blank lines are fine.
        assert!(RouteFile::parse("ocw-route 1 \n# c\n\npoints 2\n0 0 0 # a\n1 0 0\n").is_ok());
    }
}
