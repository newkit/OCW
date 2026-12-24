//! A made-up world of an underpass beside a roundabout (used by the tests
//! of `ocw-world`, `ocw-render` and `world-builder`), as the place of the
//! report of 2026-12-23: a residential street at 100 m passes at a skew
//! under a primary road at 105.5 m, just west of its roundabout, as a
//! 16 m edge tagged as a tunnel whose road lies in the open.

use std::collections::BTreeMap;

use crate::graph::{RoadClass, RoadGraph};
use crate::junction::fixtures::{Road, graph, strips};
use crate::package::{Tile, TileKey, WorldPackage};
use crate::tunnels::{Section, SectionKind, TunnelSections};

/// The lower street's surface (m) and the upper roads' above it.
pub const LOWER_Y: f64 = 100.0;
pub const GAP_M: f64 = 5.5;
/// Where the two cross (x, z).
pub const AT: [f64; 2] = [500.0, 500.0];
/// Edge indices: the street before, under and behind the road; the road.
pub const BEFORE: usize = 0;
pub const UNDER: usize = 1;
pub const BEHIND: usize = 2;
pub const ROAD: usize = 3;

/// How the underpass is mapped and built.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    /// The street's angle to the road (degrees; 90: square).
    pub angle_deg: f64,
    /// The road's height above the street (m).
    pub gap_m: f64,
    /// Whether the middle edge is tagged as a tunnel, and its sections.
    pub tunnel: Option<SectionKind>,
    /// A hill of this height over the upper road's level lies over it all
    /// (m; the street runs through it): no cutting.
    pub hill_m: Option<f64>,
    /// How much the street turns where the tunnel begins (degrees).
    pub bend_deg: f64,
    /// How steep the street falls along its direction (rise over run).
    pub fall: f64,
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            angle_deg: 60.0,
            gap_m: GAP_M,
            tunnel: Some(SectionKind::Open),
            hill_m: None,
            bend_deg: 0.0,
            fall: 0.0,
        }
    }
}

impl Shape {
    /// The street's direction (x, z).
    pub fn dir(&self) -> [f64; 2] {
        let a = self.angle_deg.to_radians();
        [a.cos(), a.sin()]
    }
}

/// The roads: the street (three edges), the primary and its roundabout of
/// 14 m radius, whose nearest carriageway edge lies 8 m east of the
/// crossing.
pub fn roads(s: &Shape) -> RoadGraph {
    let (d, up) = (s.dir(), LOWER_Y + s.gap_m);
    let on = |l: f64| [AT[0] + d[0] * l, AT[1] + d[1] * l];
    let (r, c) = (14.0, [AT[0] + 26.0, AT[1]]);
    let ring = |deg: f64| {
        let a = deg.to_radians();
        [c[0] + r * a.cos(), c[1] + r * a.sin()]
    };
    // The street's first stretch, turned round the tunnel's begin.
    let bend = s.bend_deg.to_radians();
    let (sin, cos) = bend.sin_cos();
    let b = [d[0] * cos - d[1] * sin, d[0] * sin + d[1] * cos];
    let first = [on(-8.0)[0] - b[0] * 72.0, on(-8.0)[1] - b[1] * 72.0];
    let v = [
        first,
        on(-8.0),
        on(8.0),
        on(80.0),
        [300.0, AT[1]],
        ring(180.0),
        ring(0.0),
        [700.0, AT[1]],
    ];
    let arc = |from: f64, to: f64| -> Vec<[f64; 2]> {
        (0..=12)
            .map(|k| ring(from + (to - from) * f64::from(k) / 12.0))
            .collect()
    };
    // (`from`: where along the street the edge begins.)
    let fall = s.fall;
    let street = |a, b, from: f64| {
        Road::straight(&v, a, b, RoadClass::Residential, 5.0, move |l| {
            LOWER_Y - fall * (from + l)
        })
    };
    let ring_road = |from, to, points| Road {
        from,
        to,
        points,
        class: RoadClass::Primary,
        width_m: 7.0,
        height: Box::new(move |_| up),
    };
    let mut g = graph(
        &v,
        vec![
            street(0, 1, -80.0),
            street(1, 2, -8.0),
            street(2, 3, 8.0),
            Road::straight(&v, 4, 5, RoadClass::Primary, 8.0, move |_| up),
            ring_road(5, 6, arc(180.0, 360.0)),
            ring_road(6, 5, arc(0.0, 180.0)),
            Road::straight(&v, 6, 7, RoadClass::Primary, 8.0, move |_| up),
        ],
    );
    g.edges[UNDER].tunnel = s.tunnel.is_some();
    g
}

/// The world of [`roads`]: one tile of 1 km, its ground every 5 m – just
/// under the upper roads, cut down to the street beside it with 45° slopes
/// (through under the road too, as the world builder settles it), or the
/// hill.
pub fn world(s: &Shape) -> WorldPackage {
    let g = roads(s);
    let d = s.dir();
    let up = LOWER_Y + s.gap_m - 0.08;
    let height = |x: f64, z: f64| -> f64 {
        if let Some(h) = s.hill_m {
            return up + h;
        }
        let q = [x - AT[0], z - AT[1]];
        let lat = (q[1] * d[0] - q[0] * d[1]).abs();
        let along = q[0] * d[0] + q[1] * d[1];
        let on = along.abs();
        // The street's ends climb out of the cutting's ends.
        let off = (lat - 5.5).max(on - 85.0).max(0.0);
        (LOWER_Y - s.fall * along - 0.08 + off).min(up)
    };
    let mut pkg = package("Underpass", g, &height);
    if let Some(kind) = s.tunnel {
        let e = &pkg.graph.as_ref().expect("made with it").edges[UNDER];
        pkg.look.tunnels = Some(TunnelSections {
            edges: BTreeMap::from([(
                e.id.0,
                vec![Section {
                    from: 0.0,
                    to: e.length_m(),
                    kind,
                }],
            )]),
        });
    }
    pkg
}

/// A world of the roads `g` in one tile of 1 km, its ground `height` (x, z)
/// every 5 m.
pub fn package(name: &str, g: RoadGraph, height: &dyn Fn(f64, f64) -> f64) -> WorldPackage {
    let n = 201u32;
    let heights = (0..n * n)
        .map(|i| height(f64::from(i % n) * 5.0, f64::from(i / n) * 5.0) as f32)
        .collect();
    let key = TileKey { x: 0, z: 0 };
    let roads = strips(&g)
        .into_iter()
        .filter(|(e, _)| !g.edges[*e].tunnel)
        .map(|(_, s)| s)
        .collect();
    WorldPackage {
        name: name.into(),
        origin: (47.0, 9.0),
        tile_size_m: 1000.0,
        samples: n,
        tiles: BTreeMap::from([(
            key,
            Tile {
                key,
                heights,
                roads,
            },
        )]),
        graph: Some(g.into()),
        landuse: None,
        buildings: None,
        bridges: None,
        routes: vec![],
        region: None,
        time_zone: None,
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions: None,
        traffic: None,
        aero: None,
        projection: None,
    }
}
