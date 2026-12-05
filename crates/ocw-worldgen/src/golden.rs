//! The golden set (spec 4.8.10 part 7, W1): reference places of the worlds
//! with the bound each must keep, measured on every build of their area –
//! the junctions of 4.8.8's worst cases, today's worst finds and places of
//! the other classes (`worlds/golden.toml`).
//!
//! A case names its world, its place (latitude / longitude, or package
//! metres `x` / `z` of today's package where no coordinates were noted),
//! a findings class ([`crate::findings::classify`]'s names) and the bound:
//! the largest size of that class's findings within `radius_m` (`max`, in
//! the class's unit) and / or their number (`max_count`). `since` names
//! the milestone of 4.8.10 whose stage brings the case within its bound:
//! until it is built, a case outside its bound is reported, and fails the
//! build only in strict mode ([`crate::findings::Mode::Strict`]).
//!
//! ```toml
//! ocwgolden = 1
//!
//! [[case]]
//! name = "Balzers: roads meeting 6.57 m apart"
//! world = "liechtenstein"
//! lat = 47.06879
//! lon = 9.48126
//! class = "vertex_height_mismatch"
//! max = 0.0
//! since = "W3"
//! ```

use serde::{Deserialize, Serialize};

use crate::findings::{Mode, Record};

/// The format version.
pub const FORMAT_VERSION: u32 = 1;
/// Default search radius round a case (m).
pub const RADIUS_M: f64 = 30.0;

/// The golden set file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoldenSet {
    pub ocwgolden: u32,
    #[serde(default, rename = "case")]
    pub cases: Vec<Case>,
}

/// One reference place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub name: String,
    /// The world (package stem: `liechtenstein`, `blackforest-north`, …).
    pub world: String,
    #[serde(default)]
    pub lat: Option<f64>,
    #[serde(default)]
    pub lon: Option<f64>,
    /// Package metres of today's package (where no lat / lon was noted).
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub z: Option<f64>,
    #[serde(default = "radius")]
    pub radius_m: f64,
    /// The findings class.
    pub class: String,
    /// Largest size allowed (the class's unit).
    #[serde(default)]
    pub max: Option<f64>,
    /// Most findings allowed.
    #[serde(default)]
    pub max_count: Option<usize>,
    /// The milestone that brings it within its bound (`W2` …); none: it
    /// holds today.
    #[serde(default)]
    pub since: Option<String>,
    /// Where it comes from (the spec's section, the scene).
    #[serde(default)]
    pub note: String,
}

fn radius() -> f64 {
    RADIUS_M
}

impl GoldenSet {
    /// Reads and checks a golden set.
    pub fn parse(text: &str) -> Result<Self, String> {
        let s: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if s.ocwgolden != FORMAT_VERSION {
            return Err(format!(
                "ocwgolden {}: this builder reads {FORMAT_VERSION}",
                s.ocwgolden
            ));
        }
        for c in &s.cases {
            let latlon = c.lat.is_some() && c.lon.is_some();
            let xz = c.x.is_some() && c.z.is_some();
            if !latlon && !xz {
                return Err(format!("{}: needs lat / lon or x / z", c.name));
            }
            if crate::findings::class_by_name(&c.class).is_none() {
                return Err(format!("{}: unknown class {}", c.name, c.class));
            }
            if c.max.is_none() && c.max_count.is_none() {
                return Err(format!("{}: needs max or max_count", c.name));
            }
        }
        Ok(s)
    }

    /// The cases of `world`.
    pub fn of_world<'a>(&'a self, world: &'a str) -> impl Iterator<Item = &'a Case> + 'a {
        self.cases.iter().filter(move |c| c.world == world)
    }
}

/// A case measured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub name: String,
    pub class: String,
    pub count: usize,
    pub worst: f64,
    pub within: bool,
    /// Outside its bound and failing the build in this mode.
    pub fails: bool,
    pub since: Option<String>,
}

fn metres_apart(lat0: f64, lon0: f64, lat1: f64, lon1: f64) -> f64 {
    let r = 6_371_000.0;
    let dlat = (lat1 - lat0).to_radians();
    let dlon = (lon1 - lon0).to_radians() * ((lat0 + lat1) / 2.0).to_radians().cos();
    r * dlat.hypot(dlon)
}

/// Measures `case` on a world's findings.
pub fn measure(case: &Case, records: &[Record], mode: Mode) -> Outcome {
    let near = |r: &Record| match (case.lat, case.lon, case.x, case.z) {
        (Some(la), Some(lo), _, _) => metres_apart(la, lo, r.lat, r.lon) <= case.radius_m,
        (_, _, Some(x), Some(z)) => (r.x - x).hypot(r.z - z) <= case.radius_m,
        _ => false,
    };
    let hits: Vec<&Record> = records
        .iter()
        .filter(|r| r.class == case.class && near(r))
        .collect();
    let worst = hits.iter().map(|r| r.size).fold(0.0, f64::max);
    let within = case
        .max
        .is_none_or(|m| hits.is_empty() || worst <= m + 1e-9)
        && case.max_count.is_none_or(|m| hits.len() <= m);
    let fails = !within && (case.since.is_none() || mode == Mode::Strict) && mode != Mode::Report;
    Outcome {
        name: case.name.clone(),
        class: case.class.clone(),
        count: hits.len(),
        worst,
        within,
        fails,
        since: case.since.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::findings::Severity;

    fn rec(class: &str, lat: f64, lon: f64, size: f64) -> Record {
        Record {
            class: class.into(),
            invariant: "I6".into(),
            severity: Severity::Quality,
            key: "junction.seam".into(),
            lat,
            lon,
            x: 0.0,
            z: 0.0,
            tile: [0, 0],
            size,
            unit: "m".into(),
            amount: 1.0,
            osm_ways: vec![],
            edge: None,
            vertex: None,
            stage: String::new(),
            note: String::new(),
        }
    }

    const SET: &str = r#"
ocwgolden = 1

[[case]]
name = "A seam"
world = "testland"
lat = 47.0
lon = 9.0
class = "junction_seam"
max = 0.02
since = "W3"

[[case]]
name = "No mismatch"
world = "testland"
x = 10.0
z = 20.0
radius_m = 5.0
class = "vertex_height_mismatch"
max_count = 0
"#;

    #[test]
    fn the_golden_set_reads_and_measures() {
        let s = GoldenSet::parse(SET).unwrap();
        assert_eq!(s.cases.len(), 2);
        assert_eq!(s.of_world("testland").count(), 2);
        assert_eq!(s.of_world("elsewhere").count(), 0);
        assert_eq!(s.cases[0].radius_m, RADIUS_M);
        // A seam of 1.1 m 10 m away: outside the bound, pending until W3.
        let near = rec("junction_seam", 47.0 + 10.0 / 111_195.0, 9.0, 1.1);
        let far = rec("junction_seam", 47.01, 9.0, 3.0);
        let o = measure(&s.cases[0], &[near.clone(), far.clone()], Mode::Fail);
        assert_eq!(o.count, 1);
        assert!((o.worst - 1.1).abs() < 1e-9);
        assert!(!o.within && !o.fails);
        assert!(measure(&s.cases[0], &[near], Mode::Strict).fails);
        assert!(measure(&s.cases[0], &[far], Mode::Fail).within);
        // A case without `since` fails at once.
        let mut m = rec("vertex_height_mismatch", 0.0, 0.0, 0.3);
        m.x = 12.0;
        m.z = 21.0;
        let o = measure(&s.cases[1], std::slice::from_ref(&m), Mode::Fail);
        assert!(o.fails);
        assert!(!measure(&s.cases[1], &[m], Mode::Report).fails);
    }

    #[test]
    fn bad_sets_are_refused() {
        assert!(GoldenSet::parse("ocwgolden = 2").is_err());
        let no_place = "ocwgolden = 1\n[[case]]\nname = \"a\"\nworld = \"w\"\nclass = \"junction_seam\"\nmax = 0.1\n";
        assert!(GoldenSet::parse(no_place).unwrap_err().contains("lat"));
        let bad_class = "ocwgolden = 1\n[[case]]\nname = \"a\"\nworld = \"w\"\nlat = 1.0\nlon = 2.0\nclass = \"nonsense\"\nmax = 0.1\n";
        assert!(
            GoldenSet::parse(bad_class)
                .unwrap_err()
                .contains("unknown class")
        );
        let no_bound = "ocwgolden = 1\n[[case]]\nname = \"a\"\nworld = \"w\"\nlat = 1.0\nlon = 2.0\nclass = \"junction_seam\"\n";
        assert!(GoldenSet::parse(no_bound).is_err());
    }

    /// The repository's golden set reads.
    #[test]
    fn the_repository_golden_set_is_valid() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../worlds/golden.toml");
        let text = std::fs::read_to_string(path).expect("worlds/golden.toml");
        let s = GoldenSet::parse(&text).unwrap();
        assert!(s.cases.len() >= 15, "{}", s.cases.len());
        for w in ["liechtenstein", "blackforest-north", "tenerife", "andorra"] {
            assert!(s.of_world(w).count() > 0, "{w}");
        }
    }
}
