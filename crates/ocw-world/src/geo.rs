//! Map projections of the worlds (spec 4.3, 2.8, 4.7.3 KP, 4.7.4 Q1).
//!
//! A world's local metres are x east, z south (the crate convention). Two
//! kinds turn latitude / longitude into them:
//!
//! - [`LocalProjection`], the rule every package used up to spec 8.21: an
//!   equirectangular plane around a fixed origin, the east–west scale kept
//!   at the origin's latitude. Exact north–south; east–west off by the
//!   ratio of the cosines (+2.1 % in Karlsruhe for an origin at 47.92 N), so
//!   fine for pilot-sized regions of a few tens of kilometres. Packages
//!   without a projection section (`PROJ`) keep it and load unchanged.
//! - [`UtmFrame`]: UTM, the transverse Mercator in its standard 6° zones
//!   (WGS84 ellipsoid, Krüger series to the fourth order in `n`: better
//!   than a millimetre inside a zone, checked against PROJ), shifted so that the package's origin is
//!   near local (0, 0): local x = E − E0, z = −(N − N0) with (E0, N0) whole
//!   kilometres of the zone's grid, so packages of one zone differ by whole
//!   tiles and line up with the official DEM tiles. The scale error is at
//!   most −0.04 % on the central meridian and about +0.1 % at a zone's edge
//!   at the equator (decision 4.7.4 Q1 (a): the global grid in UTM zones).
//!
//! [`Projection`] is either; packages carry one ([`WorldPackage::projection`](
//! crate::package::WorldPackage::projection)), `world-builder` projects
//! OSM data with it and the client unprojects ride positions with it (the
//! GPS line, the FIT track, places).

/// Mean Earth radius in metres.
pub const EARTH_RADIUS_M: f64 = 6_371_008.8;

/// WGS84 semi-major axis (m).
pub const WGS84_A: f64 = 6_378_137.0;
/// WGS84 flattening.
pub const WGS84_F: f64 = 1.0 / 298.257_223_563;
/// UTM scale on the central meridian.
pub const UTM_K0: f64 = 0.9996;
/// UTM false easting (m).
pub const UTM_FALSE_EASTING: f64 = 500_000.0;
/// UTM false northing in the southern hemisphere (m).
pub const UTM_FALSE_NORTHING_SOUTH: f64 = 10_000_000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalProjection {
    pub lat0: f64,
    pub lon0: f64,
    cos_lat0: f64,
}

impl LocalProjection {
    pub fn new(lat0: f64, lon0: f64) -> Self {
        Self {
            lat0,
            lon0,
            cos_lat0: lat0.to_radians().cos(),
        }
    }

    /// (lat, lon) in degrees → (x east, z south) in metres.
    pub fn project(&self, lat: f64, lon: f64) -> [f64; 2] {
        let x = (lon - self.lon0).to_radians() * EARTH_RADIUS_M * self.cos_lat0;
        let north = (lat - self.lat0).to_radians() * EARTH_RADIUS_M;
        [x, -north]
    }

    /// Inverse of [`LocalProjection::project`]: (x east, z south) in metres
    /// → (lat, lon) in degrees.
    pub fn unproject(&self, p: [f64; 2]) -> (f64, f64) {
        let lat = self.lat0 + (-p[1] / EARTH_RADIUS_M).to_degrees();
        let lon = self.lon0 + (p[0] / (EARTH_RADIUS_M * self.cos_lat0)).to_degrees();
        (lat, lon)
    }
}

/// The constants of the Krüger series for WGS84 (fourth order in `n`,
/// Karney 2011; the coefficients `world-builder`'s DEM import used since
/// Phase 3 for the official UTM grids).
struct Kruger {
    /// Rectifying radius times k0.
    k0a: f64,
    alpha: [f64; 4],
    beta: [f64; 4],
    delta: [f64; 4],
    /// The first eccentricity, 2√n / (1 + n).
    e: f64,
}

fn kruger() -> Kruger {
    let f = WGS84_F;
    let n = f / (2.0 - f);
    let (n2, n3, n4) = (n * n, n * n * n, n * n * n * n);
    let a_rect = WGS84_A / (1.0 + n) * (1.0 + n2 / 4.0 + n4 / 64.0);
    Kruger {
        k0a: UTM_K0 * a_rect,
        alpha: [
            n / 2.0 - 2.0 * n2 / 3.0 + 5.0 * n3 / 16.0 + 41.0 * n4 / 180.0,
            13.0 * n2 / 48.0 - 3.0 * n3 / 5.0 + 557.0 * n4 / 1440.0,
            61.0 * n3 / 240.0 - 103.0 * n4 / 140.0,
            49561.0 * n4 / 161_280.0,
        ],
        beta: [
            n / 2.0 - 2.0 * n2 / 3.0 + 37.0 * n3 / 96.0 - n4 / 360.0,
            n2 / 48.0 + n3 / 15.0 - 437.0 * n4 / 1440.0,
            17.0 * n3 / 480.0 - 37.0 * n4 / 840.0,
            4397.0 * n4 / 161_280.0,
        ],
        delta: [
            2.0 * n - 2.0 * n2 / 3.0 - 2.0 * n3 + 116.0 * n4 / 45.0,
            7.0 * n2 / 3.0 - 8.0 * n3 / 5.0 - 227.0 * n4 / 45.0,
            56.0 * n3 / 15.0 - 136.0 * n4 / 35.0,
            4279.0 * n4 / 630.0,
        ],
        e: (f * (2.0 - f)).sqrt(),
    }
}

/// A UTM zone: number 1 – 60 and hemisphere.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct UtmZone {
    pub number: u8,
    pub south: bool,
}

impl UtmZone {
    /// `None` for a number outside 1 – 60.
    pub fn new(number: u8, south: bool) -> Option<Self> {
        (1..=60).contains(&number).then_some(Self { number, south })
    }

    /// The standard zone of a place: 6° bands from 180 W, with the
    /// exceptions of south-west Norway (32V) and Svalbard (31X – 37X).
    pub fn of(lat: f64, lon: f64) -> Self {
        let lon = (lon + 180.0).rem_euclid(360.0) - 180.0;
        let mut number = (((lon + 180.0) / 6.0).floor() as i32 + 1).clamp(1, 60) as u8;
        if (56.0..64.0).contains(&lat) && (3.0..12.0).contains(&lon) {
            number = 32;
        }
        if (72.0..=84.0).contains(&lat) && (0.0..42.0).contains(&lon) {
            number = match lon {
                l if l < 9.0 => 31,
                l if l < 21.0 => 33,
                l if l < 33.0 => 35,
                _ => 37,
            };
        }
        Self {
            number,
            south: lat < 0.0,
        }
    }

    /// Longitude of the zone's central meridian (degrees).
    pub fn central_meridian(&self) -> f64 {
        f64::from(self.number) * 6.0 - 183.0
    }

    fn false_northing(&self) -> f64 {
        if self.south {
            UTM_FALSE_NORTHING_SOUTH
        } else {
            0.0
        }
    }

    /// (lat, lon) in degrees → (easting, northing) in metres of this zone
    /// (also outside the zone's band, with a growing scale error).
    pub fn forward(&self, lat: f64, lon: f64) -> (f64, f64) {
        let k = kruger();
        let phi = lat.to_radians();
        let dl = (lon - self.central_meridian()).to_radians();
        let s = phi.sin();
        let t = (s.atanh() - k.e * (k.e * s).atanh()).sinh();
        let xi1 = t.atan2(dl.cos());
        let eta1 = (dl.sin() / (1.0 + t * t).sqrt()).atanh();
        let (mut xi, mut eta) = (xi1, eta1);
        for (j, a) in k.alpha.iter().enumerate() {
            let m = 2.0 * (j + 1) as f64;
            xi += a * (m * xi1).sin() * (m * eta1).cosh();
            eta += a * (m * xi1).cos() * (m * eta1).sinh();
        }
        (
            UTM_FALSE_EASTING + k.k0a * eta,
            self.false_northing() + k.k0a * xi,
        )
    }

    /// Inverse of [`UtmZone::forward`]: (easting, northing) → (lat, lon).
    pub fn inverse(&self, easting: f64, northing: f64) -> (f64, f64) {
        let k = kruger();
        let xi = (northing - self.false_northing()) / k.k0a;
        let eta = (easting - UTM_FALSE_EASTING) / k.k0a;
        let (mut xi1, mut eta1) = (xi, eta);
        for (j, b) in k.beta.iter().enumerate() {
            let m = 2.0 * (j + 1) as f64;
            xi1 -= b * (m * xi).sin() * (m * eta).cosh();
            eta1 -= b * (m * xi).cos() * (m * eta).sinh();
        }
        let chi = (xi1.sin() / eta1.cosh()).asin();
        let mut phi = chi;
        for (j, d) in k.delta.iter().enumerate() {
            phi += d * (2.0 * (j + 1) as f64 * chi).sin();
        }
        // Two fixed-point steps on the exact conformal latitude take what
        // is left of the series' truncation out of the latitude.
        for _ in 0..2 {
            let s = phi.sin();
            let chi_of_phi = (s.atanh() - k.e * (k.e * s).atanh()).sinh().atan();
            phi += chi - chi_of_phi;
        }
        let dl = eta1.sinh().atan2(xi1.cos());
        (phi.to_degrees(), self.central_meridian() + dl.to_degrees())
    }

    /// Point scale factor at (lat, lon): grid metres per metre on the
    /// ellipsoid (0.9996 on the central meridian, growing away from it).
    /// The projection is conformal, so one direction suffices: a step of
    /// 1″ along the parallel against the parallel's true length.
    pub fn scale_factor(&self, lat: f64, lon: f64) -> f64 {
        let d = 1.0 / 3600.0;
        let (e0, n0) = self.forward(lat, lon - d / 2.0);
        let (e1, n1) = self.forward(lat, lon + d / 2.0);
        (e1 - e0).hypot(n1 - n0)
            / (prime_vertical_radius(lat) * lat.to_radians().cos() * d.to_radians())
    }

    /// Grid convergence at (lat, lon) in degrees: the angle from true
    /// north to grid north, positive east of the central meridian in the
    /// northern hemisphere (about 2.2° at a zone's border at 48 N; what a
    /// frame between two zones rotates by, 4.7.4).
    pub fn convergence_deg(&self, lat: f64, lon: f64) -> f64 {
        let d = 1.0 / 3600.0;
        let (e0, n0) = self.forward(lat - d / 2.0, lon);
        let (e1, n1) = self.forward(lat + d / 2.0, lon);
        // True north points along +N rotated by −γ: east component < 0
        // where grid north lies east of true north.
        (-(e1 - e0)).atan2(n1 - n0).to_degrees()
    }

    /// "32N".
    pub fn label(&self) -> String {
        format!("{}{}", self.number, if self.south { 'S' } else { 'N' })
    }

    /// Parses "32N", "32n", "utm32n", "UTM 31S".
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        let s = s.strip_prefix("utm").unwrap_or(&s).trim();
        let (num, hemi) = s.split_at(s.len().checked_sub(1)?);
        let south = match hemi {
            "n" => false,
            "s" => true,
            _ => return None,
        };
        Self::new(num.trim().parse().ok()?, south)
    }
}

/// Radius of curvature in the prime vertical (m) at `lat` (degrees).
pub fn prime_vertical_radius(lat: f64) -> f64 {
    let e2 = WGS84_F * (2.0 - WGS84_F);
    WGS84_A / (1.0 - e2 * lat.to_radians().sin().powi(2)).sqrt()
}

/// Meridional radius of curvature (m) at `lat` (degrees).
pub fn meridional_radius(lat: f64) -> f64 {
    let e2 = WGS84_F * (2.0 - WGS84_F);
    WGS84_A * (1.0 - e2) / (1.0 - e2 * lat.to_radians().sin().powi(2)).powf(1.5)
}

/// Distance on the WGS84 ellipsoid (m) between two nearby points (the
/// local ellipsoidal metric at the mid latitude: exact to about 1e-7 for
/// steps up to a few kilometres; sum a line's steps for its length, the
/// "map length" a FIT export is checked against).
pub fn ellipsoid_distance_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    let mid = (a.0 + b.0) / 2.0;
    let north = meridional_radius(mid) * (b.0 - a.0).to_radians();
    let east = prime_vertical_radius(mid) * mid.to_radians().cos() * (b.1 - a.1).to_radians();
    north.hypot(east)
}

/// A UTM zone with the false origin of a package's local metres: local x
/// = E − `easting0`, z = −(N − `northing0`).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UtmFrame {
    pub zone: UtmZone,
    pub easting0: f64,
    pub northing0: f64,
}

impl UtmFrame {
    /// The frame of zone `zone` whose origin is the whole kilometre of the
    /// grid nearest to (lat, lon): packages of one zone then differ by
    /// whole 1 km tiles.
    pub fn around_in(zone: UtmZone, lat: f64, lon: f64) -> Self {
        let (e, n) = zone.forward(lat, lon);
        Self {
            zone,
            easting0: (e / 1000.0).round() * 1000.0,
            northing0: (n / 1000.0).round() * 1000.0,
        }
    }

    /// [`UtmFrame::around_in`] the standard zone of (lat, lon).
    pub fn around(lat: f64, lon: f64) -> Self {
        Self::around_in(UtmZone::of(lat, lon), lat, lon)
    }

    pub fn project(&self, lat: f64, lon: f64) -> [f64; 2] {
        let (e, n) = self.zone.forward(lat, lon);
        [e - self.easting0, -(n - self.northing0)]
    }

    pub fn unproject(&self, p: [f64; 2]) -> (f64, f64) {
        self.zone
            .inverse(self.easting0 + p[0], self.northing0 - p[1])
    }

    /// (lat, lon) of local (0, 0).
    pub fn origin(&self) -> (f64, f64) {
        self.unproject([0.0, 0.0])
    }
}

/// Which rule turns latitude / longitude into a world's metres.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProjectionKind {
    Local,
    Utm,
}

impl ProjectionKind {
    pub fn label(self) -> &'static str {
        match self {
            ProjectionKind::Local => "local",
            ProjectionKind::Utm => "utm",
        }
    }
}

/// A world's projection: the local rule or a UTM frame (see the module
/// docs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Projection {
    Local(LocalProjection),
    Utm(UtmFrame),
}

impl From<LocalProjection> for Projection {
    fn from(p: LocalProjection) -> Self {
        Projection::Local(p)
    }
}

impl From<UtmFrame> for Projection {
    fn from(p: UtmFrame) -> Self {
        Projection::Utm(p)
    }
}

impl Projection {
    /// The local rule around (lat0, lon0).
    pub fn local(lat0: f64, lon0: f64) -> Self {
        Projection::Local(LocalProjection::new(lat0, lon0))
    }

    /// UTM in the standard zone of (lat, lon), origin the nearest whole
    /// kilometre of its grid.
    pub fn utm_around(lat: f64, lon: f64) -> Self {
        Projection::Utm(UtmFrame::around(lat, lon))
    }

    /// (lat, lon) in degrees → (x east, z south) in metres.
    pub fn project(&self, lat: f64, lon: f64) -> [f64; 2] {
        match self {
            Projection::Local(p) => p.project(lat, lon),
            Projection::Utm(p) => p.project(lat, lon),
        }
    }

    /// (x east, z south) in metres → (lat, lon) in degrees.
    pub fn unproject(&self, p: [f64; 2]) -> (f64, f64) {
        match self {
            Projection::Local(l) => l.unproject(p),
            Projection::Utm(u) => u.unproject(p),
        }
    }

    /// (lat, lon) of local (0, 0): a package's `origin`.
    pub fn origin(&self) -> (f64, f64) {
        match self {
            Projection::Local(l) => (l.lat0, l.lon0),
            Projection::Utm(u) => u.origin(),
        }
    }

    pub fn kind(&self) -> ProjectionKind {
        match self {
            Projection::Local(_) => ProjectionKind::Local,
            Projection::Utm(_) => ProjectionKind::Utm,
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Projection::Local(_))
    }

    /// Scale of the map at (lat, lon) along the east–west direction: the
    /// map's metres per true metre (1 on the local rule's origin parallel,
    /// 0.9996 – 1.001 in UTM).
    pub fn scale_east_west(&self, lat: f64, lon: f64) -> f64 {
        match self {
            Projection::Local(l) => {
                l.cos_lat0 / lat.to_radians().cos() * EARTH_RADIUS_M / prime_vertical_radius(lat)
            }
            Projection::Utm(u) => u.zone.scale_factor(lat, lon),
        }
    }

    /// The exact shift from these metres into `to`'s (`x' = x + d[0]`,
    /// `z' = z + d[1]`) when both are UTM frames of one zone; `None`
    /// otherwise (other kinds go through latitude / longitude).
    pub fn utm_shift_to(&self, to: &Projection) -> Option<[f64; 2]> {
        match (self, to) {
            (Projection::Utm(a), Projection::Utm(b)) if a.zone == b.zone => {
                Some([a.easting0 - b.easting0, b.northing0 - a.northing0])
            }
            _ => None,
        }
    }

    /// "local 47.9200 N 7.9600 E" / "UTM 32N, origin E 412000 N 5309000".
    pub fn describe(&self) -> String {
        match self {
            Projection::Local(l) => format!(
                "local {:.4} {} {:.4} {}",
                l.lat0.abs(),
                if l.lat0 < 0.0 { 'S' } else { 'N' },
                l.lon0.abs(),
                if l.lon0 < 0.0 { 'W' } else { 'E' }
            ),
            Projection::Utm(u) => format!(
                "UTM {}, origin E {:.0} N {:.0}",
                u.zone.label(),
                u.easting0,
                u.northing0
            ),
        }
    }
}

/// Section tag of a package's projection (spec 4.7, 4.7.3 KP). Written
/// only for UTM packages; a package without it uses the local rule around
/// its header origin.
pub const PROJECTION_TAG: &[u8; 4] = b"PROJ";
/// Layout version inside the projection section.
const PROJECTION_VERSION: u32 = 1;

/// The `PROJ` payload: version u32, kind u8 (1 = UTM), then for UTM the
/// zone number u8, the hemisphere u8 (0 north, 1 south) and the false
/// origin easting, northing (f64, m).
pub fn write_projection(p: &Projection, out: &mut Vec<u8>) {
    out.extend(PROJECTION_VERSION.to_le_bytes());
    match p {
        Projection::Local(l) => {
            out.push(0);
            out.extend(l.lat0.to_le_bytes());
            out.extend(l.lon0.to_le_bytes());
        }
        Projection::Utm(u) => {
            out.push(1);
            out.push(u.zone.number);
            out.push(u8::from(u.zone.south));
            out.extend(u.easting0.to_le_bytes());
            out.extend(u.northing0.to_le_bytes());
        }
    }
}

/// Reads a `PROJ` payload; a newer layout or an unknown kind is an error
/// (the package's metres could not be placed on the globe).
pub fn read_projection(b: &[u8]) -> Result<Projection, String> {
    let take = |at: usize, n: usize| -> Result<&[u8], String> {
        b.get(at..at + n)
            .ok_or_else(|| "projection section is truncated".to_string())
    };
    let f64_at = |at: usize| -> Result<f64, String> {
        Ok(f64::from_le_bytes(
            take(at, 8)?.try_into().expect("8 bytes"),
        ))
    };
    let version = u32::from_le_bytes(take(0, 4)?.try_into().expect("4 bytes"));
    if version != PROJECTION_VERSION {
        return Err(format!(
            "projection section version {version} is not supported; please update"
        ));
    }
    match take(4, 1)?[0] {
        0 => Ok(Projection::local(f64_at(5)?, f64_at(13)?)),
        1 => {
            let z = take(5, 2)?;
            let zone = UtmZone::new(z[0], z[1] != 0)
                .ok_or_else(|| format!("UTM zone {} is not valid", z[0]))?;
            Ok(Projection::Utm(UtmFrame {
                zone,
                easting0: f64_at(7)?,
                northing0: f64_at(15)?,
            }))
        }
        k => Err(format!(
            "projection kind {k} is not supported (this build knows local and UTM); please update"
        )),
    }
}

#[cfg(test)]
mod tests;
