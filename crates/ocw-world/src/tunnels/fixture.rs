//! A made-up world of one road through a hill (used by the tests of
//! `ocw-world`, `ocw-render` and `world-builder`): along x at z = 500, the
//! tunnel from x = 400 to 600, forest all over it. The hill's slope comes
//! down over the road in front of both portals, as the 5 m terrain grid
//! makes it in the real worlds (the Steg tunnel's upper end, 2026-12-24).

use std::collections::BTreeMap;

use crate::graph::RoadClass;
use crate::junction::fixtures::{Road, graph};
use crate::package::{TileKey, WorldPackage};
use crate::tunnels::{Section, SectionKind, TunnelSections};

/// The road's height at x = 500 (m).
pub const LEVEL: f64 = 100.0;
/// The tunnel's roofed stretch (x).
pub const FROM: f64 = 400.0;
pub const TO: f64 = 600.0;
/// The tunnel's edge in the graph.
pub const TUNNEL: usize = 1;

/// How the tunnel lies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    pub kind: SectionKind,
    pub width_m: f64,
    /// How much farther out the slope begins per metre to the right of the
    /// road (0: square to it).
    pub skew: f64,
    /// The slope's rise over run.
    pub rise: f64,
    /// Where on the road the slope begins in front of the portals (m).
    pub before_m: f64,
    /// The road's grade.
    pub grade: f64,
    /// The road in front of the portals bends with this radius (m; 0:
    /// straight).
    pub radius: f64,
    /// The tunnel's way ends right at its portals and others go on (else
    /// 20 m of open road at each end are part of it).
    pub joined: bool,
    /// The road turns off by this at the end of the tunnel's way (degrees).
    pub turn: f64,
    /// No road goes on at the tunnel's ends.
    pub dead_end: bool,
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            kind: SectionKind::Bored,
            width_m: 6.5,
            skew: 0.0,
            rise: 0.7,
            before_m: 6.0,
            grade: 0.0,
            radius: 0.0,
            joined: false,
            turn: 0.0,
            dead_end: false,
        }
    }
}

impl Shape {
    fn road_y(&self, x: f64) -> f64 {
        LEVEL + self.grade * (x - 500.0)
    }

    /// The ground at (x, z).
    pub fn ground(&self, x: f64, z: f64) -> f64 {
        let across = self.skew * (z - 500.0);
        let u = (x - (FROM - self.before_m) + across).min(TO + self.before_m - x + across);
        let road = self.road_y(x);
        if u <= 0.0 {
            road - 0.3
        } else {
            road - 0.3 + (u * self.rise).min(30.0)
        }
    }

    /// The road from the end `x` of the tunnel's edge outwards (`out` −1 or
    /// +1), 80 m.
    fn outside(&self, x: f64, out: f64) -> Vec<[f64; 2]> {
        (0..=40)
            .map(|k| {
                let s = f64::from(k) * 2.0;
                if self.dead_end {
                    return [x + out * s, 700.0]; // some other road
                }
                if self.radius <= 0.0 {
                    let (sin, cos) = self.turn.to_radians().sin_cos();
                    return [x + out * s * cos, 500.0 + s * sin];
                }
                let a = s / self.radius;
                [
                    x + out * self.radius * a.sin(),
                    500.0 + self.radius * (1.0 - a.cos()),
                ]
            })
            .collect()
    }
}

/// The world of `s`.
pub fn world(s: &Shape) -> WorldPackage {
    let open = if s.joined { 0.0 } else { 20.0 };
    let (a, b) = (FROM - open, TO + open);
    let mut before = s.outside(a, -1.0);
    before.reverse();
    let behind = s.outside(b, 1.0);
    let v = [
        before[0],
        [a, 500.0],
        [b, 500.0],
        behind[40],
        before[40],
        behind[0],
    ];
    let (end, start) = if s.dead_end { (4, 5) } else { (1, 2) };
    // (The road's heights go by its length, also where it turns off.)
    let (shape, first) = (*s, a - 80.0);
    let road = |from: u32, to: u32, points: Vec<[f64; 2]>, x0: f64| Road {
        from,
        to,
        points,
        class: RoadClass::Secondary,
        width_m: s.width_m,
        height: Box::new(move |l| shape.road_y(x0 + l)),
    };
    let mut g = graph(
        &v,
        vec![
            road(0, end, before, first),
            road(1, 2, vec![[a, 500.0], [b, 500.0]], a),
            road(start, 3, behind, b),
        ],
    );
    g.edges[TUNNEL].tunnel = true;
    let mut pkg = crate::passages::fixture::package("Hill", g, &|x, z| s.ground(x, z));
    let sec = |from, to, kind| Section { from, to, kind };
    let sections = if s.joined {
        vec![sec(0.0, TO - FROM, s.kind)]
    } else {
        vec![
            sec(0.0, open, SectionKind::Open),
            sec(open, open + TO - FROM, s.kind),
            sec(open + TO - FROM, 2.0 * open + TO - FROM, SectionKind::Open),
        ]
    };
    let e = &pkg.graph.as_ref().expect("made with it").edges[TUNNEL];
    pkg.look.tunnels = Some(TunnelSections {
        edges: BTreeMap::from([(e.id.0, sections)]),
    });
    let key = TileKey { x: 0, z: 0 };
    pkg.landuse = Some(crate::landuse::LandUse {
        cells: 100,
        tiles: BTreeMap::from([(
            key,
            crate::landuse::LandUseTile {
                classes: vec![crate::landuse::LandClass::Forest; 100 * 100],
                water: Vec::new(),
            },
        )]),
    });
    pkg
}

/// The shapes a portal must close in: straight and skewed, bent, steep,
/// climbing, narrow and wide, the way ending at the portal (the road turning
/// off there, or none going on), a box.
pub fn shapes() -> Vec<(&'static str, Shape)> {
    let d = Shape::default();
    vec![
        ("straight", d),
        ("skewed", Shape { skew: 0.8, ..d }),
        ("skewed the other way", Shape { skew: -1.2, ..d }),
        ("bent", Shape { radius: 35.0, ..d }),
        (
            "steep",
            Shape {
                rise: 1.6,
                before_m: 5.0,
                ..d
            },
        ),
        ("climbing", Shape { grade: 0.12, ..d }),
        ("narrow", Shape { width_m: 3.0, ..d }),
        (
            "wide",
            Shape {
                width_m: 11.0,
                skew: 0.4,
                ..d
            },
        ),
        ("joined", Shape { joined: true, ..d }),
        (
            "joined, skewed, bent and climbing",
            Shape {
                joined: true,
                skew: 0.7,
                radius: 40.0,
                grade: 0.08,
                ..d
            },
        ),
        (
            "turning off at the portal",
            Shape {
                joined: true,
                turn: 35.0,
                ..d
            },
        ),
        (
            "a corner at the portal",
            Shape {
                joined: true,
                turn: 80.0,
                width_m: 3.0,
                before_m: 3.0,
                ..d
            },
        ),
        (
            "turning off at the portal, climbing",
            Shape {
                joined: true,
                turn: 35.0,
                grade: 0.08,
                ..d
            },
        ),
        (
            "a corner at the portal, climbing",
            Shape {
                joined: true,
                turn: 80.0,
                width_m: 3.0,
                before_m: 3.0,
                grade: 0.06,
                ..d
            },
        ),
        (
            "a dead end",
            Shape {
                joined: true,
                dead_end: true,
                ..d
            },
        ),
        (
            "a box",
            Shape {
                kind: SectionKind::Box,
                ..d
            },
        ),
        (
            "bare",
            Shape {
                rise: 0.2,
                before_m: 2.0,
                ..d
            },
        ),
    ]
}

/// The world of `s` with a path over its tunnel at `x`, `y` metres high.
pub fn crossed(s: &Shape, x: f64, y: f64) -> WorldPackage {
    let mut pkg = world(s);
    let g = std::sync::Arc::make_mut(pkg.graph.as_mut().expect("roads"));
    let first = g.vertices.len() as u32;
    let ends = [[x, 460.0], [x, 540.0]];
    g.vertices.extend(ends);
    let mut e = g.edges[TUNNEL].clone();
    e.id.0 += 100;
    (e.from.0, e.to.0) = (first, first + 1);
    e.points = ends.to_vec();
    (e.tunnel, e.class, e.width_m) = (false, RoadClass::Path, 1.8);
    e.profile.fill(y);
    g.edges.push(e);
    pkg
}

/// Where three tunnels meet in [`square`] (x, z), and a corner of the square
/// there that lies in none of their tubes.
pub const SQUARE_AT: [f64; 2] = [500.0, 500.0];
pub const SQUARE_CORNER: [f64; 2] = [506.0, 506.0];

/// Three tunnels that meet in one square, `over` metres of ground over their
/// roads: from the west, to the east and to the south, 120 m each.
pub fn square(over: f64) -> WorldPackage {
    use crate::junction::place::{PLACE_SOLVED, PieceTag, PlaceMember, PlaceRing, StoredPlace};
    use crate::junction::section::{JunctionData, JunctionIndex};
    let v = [[380.0, 500.0], SQUARE_AT, [620.0, 500.0], [500.0, 620.0]];
    let road = |a: u32, b: u32| Road::straight(&v, a, b, RoadClass::Secondary, 6.5, |_| LEVEL);
    let mut g = graph(&v, vec![road(0, 1), road(1, 2), road(1, 3)]);
    for e in &mut g.edges {
        e.tunnel = true;
    }
    let member = |edge: u32, s0: f32, s1: f32| PlaceMember {
        edge,
        s0,
        s1,
        inner: false,
        open: [edge == 0, edge != 0],
    };
    // Its corners rounded between the roads' edges.
    let round = [[12.0, 3.6], [8.0, 5.0], [5.0, 8.0], [3.6, 12.0]];
    let mut pts = vec![[-16.0, -3.25], [16.0, -3.25], [16.0, 3.25]];
    pts.extend(round);
    pts.extend([[3.25, 16.0], [-3.25, 16.0]]);
    pts.extend(round.iter().rev().map(|p| [-p[0], p[1]]));
    pts.push([-16.0, 3.25]);
    let place = StoredPlace {
        flags: PLACE_SOLVED,
        centre: SQUARE_AT,
        arms: 3,
        members: vec![
            member(0, 104.0, 120.0),
            member(1, 0.0, 16.0),
            member(2, 0.0, 16.0),
        ],
        heights: vec![LEVEL as f32; pts.len()],
        outer: vec![PlaceRing {
            tags: vec![PieceTag::Fillet; pts.len()],
            pts,
        }],
        ..Default::default()
    };
    let index = JunctionIndex {
        flags: 0,
        fingerprint: g.fingerprint(),
        vertex_count: g.vertices.len() as u32,
        rules: Default::default(),
        places: vec![place].into(),
    };
    let whole = |i: usize| {
        let to = g.edges[i].length_m();
        let kind = SectionKind::Bored;
        (
            g.edges[i].id.0,
            vec![Section {
                from: 0.0,
                to,
                kind,
            }],
        )
    };
    let edges = (0..3).map(whole).collect();
    let mut pkg = crate::passages::fixture::package("Square", g, &|_, _| LEVEL + over);
    pkg.look.tunnels = Some(TunnelSections { edges });
    pkg.junctions = Some(
        JunctionData {
            index: Some(index.into()),
            ..Default::default()
        }
        .into(),
    );
    pkg
}
