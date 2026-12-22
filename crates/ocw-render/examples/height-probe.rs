//! Where the riders and the road vehicles do not follow the road that is
//! drawn: every road of a package is ridden and driven without a window
//! (each edge into every exit at its end), and the height the avatar and
//! the car are drawn at is compared with the drawn carriageway under them.
//!
//! ```text
//! cargo run -p ocw-render --release --example height-probe -- PKG [--csv OUT.csv]
//!     [--old-cars] [--top N] [--at X,Z,R]...
//! ```
//!
//! - **offset**: the drawn thing is more than [`OFF_M`] above or below the
//!   carriageway it is on;
//! - **bump**: its height above that carriageway changes by more than
//!   [`BUMP_M`] within [`WINDOW_M`] of road – it goes up or down where the
//!   road drawn under it does not.
//!
//! `--old-cars` places the cars as before 2026-12-21 (the edge's profile
//! and the terrain's slope), for the counts before and after. `--at` prints
//! every sample within R of a spot, with everything drawn there.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write as _;
use std::sync::Arc;

use bevy::math::Vec2;
use ocw_core::ProfileId;
use ocw_render::junction_mesh::PackageJunctions;
use ocw_render::riders::avatar_transform_on;
use ocw_render::road_mesh::Kind;
use ocw_render::road_rules::{Near, TileRoads, Who, tile_roads};
use ocw_render::traffic::body_tilt;
use ocw_render::{Ground, Pavement, ROAD_SURFACE_LIFT_M};
use ocw_sim::RiderState;
use ocw_sim::traffic::{lateral_offset, world};
use ocw_world::package::TileKey;
use ocw_world::path::Segment;
use ocw_world::{RidePath, RoadNetwork, Track, WorldPackage};

const OFF_M: f64 = 0.05;
const BUMP_M: f64 = 0.04;
const WINDOW_M: f64 = 3.0;
const STEP_M: f64 = 0.5;
/// How far each side of a junction is ridden for every exit (m).
const NEAR_M: f64 = 45.0;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum What {
    Rider,
    Car,
    /// The drawn road itself: a real step or hump of the map.
    Road,
}

struct Sample {
    d: f64,
    p: [f64; 2],
    y: f64,
    drawn: Option<(f64, Who)>,
    /// The road graph's own profile there.
    profile: f64,
    pitch_err: f64,
}

struct Hit {
    what: What,
    class: &'static str,
    cause: String,
    at: [f64; 2],
    size: f64,
    edge: usize,
    /// Both roads are ways cars or road riders use (no path, track, …).
    road: bool,
}

/// The drawn carriageway at `p` nearest to `y` (within 1.5 m), unless one
/// lies over it: the highest within 1 m above that.
fn drawn(near: &Near<'_>, p: [f64; 2], y: f64) -> Option<(f64, Who)> {
    let mut all: Vec<(f64, Who)> = Vec::new();
    near.each_at(Vec2::new(p[0] as f32, p[1] as f32), |t, h| {
        if t.kind == Kind::Surface as u8 {
            all.push((f64::from(h - ROAD_SURFACE_LIFT_M), t.who));
        }
    });
    let near_y = all
        .iter()
        .filter(|h| (h.0 - y).abs() < 1.5)
        .min_by(|a, b| (a.0 - y).abs().total_cmp(&(b.0 - y).abs()))?
        .0;
    all.into_iter()
        .filter(|h| h.0 >= near_y - 1e-6 && h.0 < near_y + 1.0)
        .max_by(|a, b| a.0.total_cmp(&b.0))
}

fn who_kind(w: Who) -> &'static str {
    match w {
        Who::Edge(_) => "strip",
        Who::Patch(_) => "junction",
        Who::Place(_) => "place",
        Who::Loose(..) => "loose",
        Who::Joint => "joint",
        Who::Bridge(_) => "bridge",
    }
}

/// The findings of one walk's samples.
fn judge(what: What, edges: [usize; 2], s: &[Sample], out: &mut Vec<Hit>) {
    let own = |w: Who| match w {
        Who::Edge(e) => edges.contains(&(e as usize)),
        _ => true,
    };
    let cause = |a: &Sample| -> String {
        let (h, w) = a.drawn.expect("drawn");
        let on = if own(w) {
            who_kind(w).to_owned()
        } else {
            "another road's strip".into()
        };
        let y = if (a.y - a.profile).abs() < 0.01 {
            "stands on the edge's profile"
        } else {
            "stands off the edge's profile"
        };
        let d = if (h - a.profile).abs() < 0.01 {
            "drawn at the profile"
        } else {
            "drawn off the profile"
        };
        format!("{on}, {y}, {d}")
    };
    // Bumps: the largest change of the offset within the window.
    let (mut lo, mut last_bump, mut last_off) = (0usize, f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut last_pitch = f64::NEG_INFINITY;
    let mut open: Option<usize> = None;
    for i in 0..s.len() {
        while s[i].d - s[lo].d > WINDOW_M {
            lo += 1;
        }
        let Some((h, _)) = s[i].drawn else { continue };
        let e = s[i].y - h;
        if e.abs() > OFF_M {
            if s[i].d - last_off > 10.0 {
                out.push(Hit {
                    what,
                    class: "offset",
                    cause: cause(&s[i]),
                    at: s[i].p,
                    size: e,
                    edge: edges[0],
                    road: false,
                });
            } else if let Some(x) = out.iter_mut().rev().find(|x| x.class == "offset")
                && e.abs() > x.size.abs()
            {
                (x.size, x.at, x.cause) = (e, s[i].p, cause(&s[i]));
            }
            last_off = s[i].d;
        }
        if s[i].pitch_err.abs() > 0.03 {
            if s[i].d - last_pitch > 10.0 {
                out.push(Hit {
                    what,
                    class: "pitch",
                    cause: cause(&s[i]),
                    at: s[i].p,
                    size: s[i].pitch_err,
                    edge: edges[0],
                    road: false,
                });
            } else if let Some(x) = out.iter_mut().rev().find(|x| x.class == "pitch")
                && s[i].pitch_err.abs() > x.size.abs()
            {
                (x.size, x.at) = (s[i].pitch_err, s[i].p);
            }
            last_pitch = s[i].d;
        }
        let worst = s[lo..i]
            .iter()
            .filter_map(|a| Some((e - (a.y - a.drawn?.0), a)))
            .max_by(|a, b| a.0.abs().total_cmp(&b.0.abs()));
        let Some((b, a)) = worst else { continue };
        if b.abs() > BUMP_M {
            // The sample that is off is the cause, not the one that is on.
            let bad = if e.abs() > (a.y - a.drawn.expect("drawn").0).abs() {
                &s[i]
            } else {
                a
            };
            if s[i].d - last_bump > 10.0 || open.is_none() {
                open = Some(out.len());
                out.push(Hit {
                    what,
                    class: "bump",
                    cause: cause(bad),
                    at: bad.p,
                    size: b,
                    edge: edges[0],
                    road: false,
                });
            } else if let Some(x) = open.map(|k| &mut out[k])
                && b.abs() > x.size.abs()
            {
                (x.size, x.at, x.cause) = (b, bad.p, cause(bad));
            }
            last_bump = s[i].d;
        }
    }
}

/// The road's own humps as a wheel rides them: the drawn height more than
/// [`BUMP_M`] off the line between 1.5 m before and 1.5 m behind.
fn humps(e: usize, len: f64, s: &[Sample], out: &mut Vec<Hit>) {
    let n = (0.5 * WINDOW_M / STEP_M) as usize;
    let mut last = f64::NEG_INFINITY;
    for i in n..s.len().saturating_sub(n) {
        let (Some(a), Some((m, w)), Some(b)) = (s[i - n].drawn, s[i].drawn, s[i + n].drawn) else {
            continue;
        };
        let size = m - 0.5 * (a.0 + b.0);
        if size.abs() <= BUMP_M {
            continue;
        }
        if s[i].d - last > 10.0 {
            out.push(Hit {
                what: What::Road,
                class: "hump",
                cause: format!(
                    "{}, {}",
                    who_kind(w),
                    if (s[i].d - len).abs() < 7.0 {
                        "at the road's end"
                    } else {
                        "along the road"
                    }
                ),
                at: s[i].p,
                size,
                edge: e,
                road: false,
            });
        } else if let Some(x) = out.last_mut().filter(|x| x.class == "hump")
            && size.abs() > x.size.abs()
        {
            (x.size, x.at) = (size, s[i].p);
        }
        last = s[i].d;
    }
}

struct Probe<'a> {
    net: Arc<RoadNetwork>,
    ground: Ground,
    pavement: Pavement,
    old_cars: bool,
    size: f64,
    rig: ocw_assets::pose::BikeRig,
    _p: std::marker::PhantomData<&'a ()>,
}

impl Probe<'_> {
    fn walk(&self, near: &Near<'_>, key: TileKey, e: usize, forward: bool, out: &mut Vec<Hit>) {
        let net = &self.net;
        let len = net.geometry(e).length();
        let mut exits = net.exits(
            net.end_vertex(e, forward),
            Some((e, forward)),
            net.arriving_direction(e, forward, 30.0),
        );
        exits.retain(|x| x.edge != e);
        let n = exits.len().max(1);
        for k in 0..n {
            let mut segs = vec![Segment::whole(net, e, forward)];
            let next = exits.get(k);
            if let Some(x) = next {
                segs.push(Segment::whole(net, x.edge, x.forward));
            }
            let Ok(path) = RidePath::from_segments(net.clone(), &segs, 0.0, 0) else {
                continue;
            };
            let from = if k == 0 { 0.0 } else { (len - NEAR_M).max(0.0) };
            let to = (len + NEAR_M).min(path.end_m());
            let edges = [e, next.map_or(e, |x| x.edge)];
            let road = edges.iter().all(|&e| {
                use ocw_world::graph::RoadClass as C;
                !matches!(net.edge(e).class, C::Path | C::Track | C::Cycleway)
            });
            let before = out.len();
            for s in self.runs(key, &self.rider(near, key, &path, from, to)) {
                judge(What::Rider, edges, s, out);
                humps(e, len, s, out);
            }
            for s in self.runs(key, &self.car(near, key, e, forward, next, from)) {
                judge(What::Car, edges, s, out);
            }
            for h in &mut out[before..] {
                h.road = road;
            }
        }
    }

    /// Every sample within `r` of a spot, with everything drawn there.
    fn dump(&self, pkg: &WorldPackage, pj: Option<&PackageJunctions>, [x, z, r]: [f64; 3]) {
        let at = [x, z];
        let k = TileKey::containing([x, z], self.size);
        let tiles: Vec<TileRoads> = (-1..=1)
            .flat_map(|dz| (-1..=1).map(move |dx| (dx, dz)))
            .map(|(dx, dz)| {
                tile_roads(
                    pkg,
                    pj,
                    TileKey {
                        x: k.x + dx,
                        z: k.z + dz,
                    },
                )
            })
            .collect();
        let near = Near(tiles.iter().map(|t| &t.index).collect());
        println!("\n== spot {x:.1}, {z:.1}");
        let net = &self.net;
        let side = net.junctions().side_paths();
        for e in net.edges_near([x, z], r) {
            let ed = net.edge(e);
            println!(
                "edge {e}: {:?} {:.1} m wide, {:.1} m, vertices {} -> {}, side path {}, tunnel {}, way {}, reach {:?}",
                ed.class,
                ed.width_m,
                net.geometry(e).length(),
                ed.from.0,
                ed.to.0,
                side.get(e).copied().unwrap_or(false),
                ed.tunnel,
                ed.osm_way,
                net.junctions().reach(net.graph(), e),
            );
        }
        let show = |what: &str, v: &[Sample]| {
            for s in v {
                if (s.p[0] - x).hypot(s.p[1] - z) > r {
                    continue;
                }
                let mut all = Vec::new();
                near.each_at(Vec2::new(s.p[0] as f32, s.p[1] as f32), |t, h| {
                    all.push(format!(
                        "{:.3} {:?} k{}",
                        h - ROAD_SURFACE_LIFT_M,
                        t.who,
                        t.kind
                    ));
                });
                println!(
                    "  {what} d {:.1} ({:.1}, {:.1}) y {:.3} own profile {:.3} ground {:.3} pitch err {:+.3} drawn [{}]",
                    s.d,
                    s.p[0],
                    s.p[1],
                    s.y,
                    s.profile,
                    (self.ground.0)(s.p[0], s.p[1]).unwrap_or(f64::NAN),
                    s.pitch_err,
                    all.join(", ")
                );
            }
        };
        for e in net.edges_near([x, z], r) {
            for forward in [true, false] {
                let len = net.geometry(e).length();
                let exits = net.exits(
                    net.end_vertex(e, forward),
                    Some((e, forward)),
                    net.arriving_direction(e, forward, 30.0),
                );
                for x in exits.iter().filter(|x| x.edge != e) {
                    println!(" {e} {} -> {}", if forward { "on" } else { "back" }, x.edge);
                    let segs = [
                        Segment::whole(net, e, forward),
                        Segment::whole(net, x.edge, x.forward),
                    ];
                    let path = RidePath::from_segments(net.clone(), &segs, 0.0, 0).expect("a path");
                    let from = (len - NEAR_M).max(0.0);
                    let to = (len + NEAR_M).min(path.end_m());
                    for t in 0..tiles.len() as i32 {
                        let key = TileKey {
                            x: k.x + t % 3 - 1,
                            z: k.z + t / 3 - 1,
                        };
                        let v = self.rider(&near, key, &path, from, to);
                        show("rider", &v);
                        for s in v.iter().filter(|s| {
                            (s.p[0] - at[0]).hypot(s.p[1] - at[1]) < r
                                && s.drawn.is_none_or(|h| (h.0 - s.y).abs() > 0.04)
                        }) {
                            let l = ocw_sim::ride::line(&path, s.d);
                            let hs: Vec<String> = (-3..=3)
                                .map(|k| {
                                    let d = s.d + f64::from(k) * 0.25;
                                    let q = path.sample(d).offset_position(l);
                                    format!(
                                        "{:.3}/{:.3}",
                                        path.surface_height(d, l),
                                        drawn(&near, [q[0], q[2]], q[1]).map_or(f64::NAN, |h| h.0)
                                    )
                                })
                                .collect();
                            println!(
                                "    OFF d {:.1} lateral {l:.2} ridden/drawn each 0.25 m: {}",
                                s.d,
                                hs.join(" ")
                            );
                        }
                        show("car", &self.car(&near, key, e, forward, Some(x), from));
                    }
                }
            }
        }
    }

    fn in_tile(&self, key: TileKey, p: [f64; 2]) -> bool {
        TileKey::containing(p, self.size) == key
    }

    /// The samples' unbroken runs.
    fn runs<'s>(&self, _key: TileKey, s: &'s [Sample]) -> Vec<&'s [Sample]> {
        s.chunk_by(|a, b| b.d - a.d < STEP_M * 1.5).collect()
    }

    fn rider(
        &self,
        near: &Near<'_>,
        key: TileKey,
        path: &RidePath,
        from: f64,
        to: f64,
    ) -> Vec<Sample> {
        let mut out = Vec::new();
        for i in 0..=((to - from) / STEP_M) as usize {
            let d = from + i as f64 * STEP_M;
            let c = path.sample(d).position;
            if !self.in_tile(key, [c[0], c[2]]) {
                continue;
            }
            let state = RiderState {
                distance: d,
                lateral_offset: ocw_sim::ride::line(path, d),
                speed: 8.0,
                ..Default::default()
            };
            let t = avatar_transform_on(
                path,
                &state,
                Some(&self.ground),
                Some(&self.pavement),
                &self.rig,
            );
            let p = [f64::from(t.translation.x), f64::from(t.translation.z)];
            let y = f64::from(t.translation.y - ROAD_SURFACE_LIFT_M);
            // Where the wheels would stand on what is drawn: a wheel of the
            // bike's size rolls over a step of the drawn road as well.
            let under = drawn(near, p, y).and_then(|(_, w)| {
                let r = f64::from(self.rig.wheel_radius);
                let half = 0.5 * f64::from(self.rig.wheelbase);
                let hub = |along: f64| -> Option<f64> {
                    (-8..=8)
                        .map(|k| {
                            let t = f64::from(k) * r / 8.0;
                            let q = path
                                .sample(d + along + t)
                                .offset_position(state.lateral_offset);
                            let h = drawn(near, [q[0], q[2]], q[1])?.0;
                            Some(h + (r * r - t * t).max(0.0).sqrt() - r)
                        })
                        .try_fold(f64::NEG_INFINITY, |m, h| Some(m.max(h?)))
                };
                Some((0.5 * (hub(half)? + hub(-half)?), w))
            });
            out.push(Sample {
                d,
                p,
                y,
                drawn: under,
                profile: c[1],
                pitch_err: 0.0,
            });
        }
        out
    }

    fn car(
        &self,
        near: &Near<'_>,
        key: TileKey,
        e: usize,
        forward: bool,
        next: Option<&ocw_world::network::Exit>,
        from: f64,
    ) -> Vec<Sample> {
        let net = &self.net;
        let len = net.geometry(e).length();
        let mut out = Vec::new();
        let mut run = |edge: usize, fwd: bool, a: f64, b: f64, base: f64| {
            let g = net.geometry(edge);
            let l = g.length();
            let ed = net.edge(edge);
            let rule = world::edge_rule(&net.road_rules().edge(ed), ed.class);
            let i = usize::from(!fwd);
            if rule.lanes[i] == 0 {
                return;
            }
            let side = if net.keep_left { -1.0 } else { 1.0 };
            let lateral = lateral_offset(&rule, ed.width_m, 0) * side;
            let mut d = a;
            while d <= b {
                // Without the road before the first one its rear axle has
                // no place (that road's own walk covers it), and none
                // after a dead end.
                if base + d < 1.35 || (next.is_none() && base + d > len - 1.35) {
                    d += STEP_M;
                    continue;
                }
                let s = if fwd { d } else { l - d };
                let c = g.point_at(s);
                if self.in_tile(key, [c[0], c[2]]) {
                    let (p0, p1) = (g.point_at((s - 1.0).max(0.0)), g.point_at((s + 1.0).min(l)));
                    let mut h = ocw_world::network::unit([p1[0] - p0[0], p1[2] - p0[2]]);
                    if !fwd {
                        h = [-h[0], -h[1]];
                    }
                    let p = [c[0] - h[1] * lateral, c[2] + h[0] * lateral];
                    let y0 = c[1];
                    let (y, pitch) = if self.old_cars {
                        let t = body_tilt([p[0], y0, p[1]], h, 1.35, -1.35, 0.75, &*self.ground.0);
                        (f64::from(t.mid_y - ROAD_SURFACE_LIFT_M), f64::from(t.pitch))
                    } else {
                        let at = |a: f64| {
                            let q = [p[0] + h[0] * a, p[1] + h[1] * a];
                            // On along the way, as the vehicles' places.
                            let t = base + d + a;
                            let (e2, s2) = match next {
                                Some(x) if t > len => {
                                    let l2 = net.geometry(x.edge).length();
                                    let t = (t - len).min(l2);
                                    (x.edge, if x.forward { t } else { l2 - t })
                                }
                                _ => {
                                    let t = t.clamp(0.0, len);
                                    (e, if forward { t } else { len - t })
                                }
                            };
                            net.surface_height(e2, s2, q)
                        };
                        let (f, r) = (at(1.35), at(-1.35));
                        (0.5 * (f + r), ((f - r) / 2.7).atan())
                    };
                    // The drawn road's pitch over the axles.
                    let ax =
                        |a: f64| drawn(near, [p[0] + h[0] * a, p[1] + h[1] * a], y).map(|x| x.0);
                    // Its wheels on what is drawn.
                    let (under, pitch_err) = match (drawn(near, p, y), ax(1.35), ax(-1.35)) {
                        (Some((_, w)), Some(f), Some(r)) => {
                            (Some((0.5 * (f + r), w)), pitch - ((f - r) / 2.7).atan())
                        }
                        _ => (None, 0.0),
                    };
                    out.push(Sample {
                        d: base + d,
                        p,
                        y,
                        drawn: under,
                        profile: y0,
                        pitch_err,
                    });
                }
                d += STEP_M;
            }
        };
        run(e, forward, from, len, 0.0);
        if let Some(x) = next {
            let l = net.geometry(x.edge).length();
            run(x.edge, x.forward, 0.0, l.min(NEAR_M), len);
        }
        out
    }
}

fn main() {
    let mut a = std::env::args().skip(1);
    let (mut pkg, mut csv, mut old_cars, mut top) = (None, None, false, 12usize);
    let mut spots: Vec<[f64; 3]> = Vec::new();
    while let Some(x) = a.next() {
        match x.as_str() {
            "--csv" => csv = a.next(),
            "--old-cars" => old_cars = true,
            "--at" => {
                let v: Vec<f64> = a
                    .next()
                    .map(|s| s.split(',').filter_map(|x| x.parse().ok()).collect())
                    .unwrap_or_default();
                let [x, z, r] = v[..] else {
                    panic!("--at X,Z,R");
                };
                spots.push([x, z, r]);
            }
            "--top" => top = a.next().and_then(|n| n.parse().ok()).expect("--top N"),
            _ => pkg = Some(x),
        }
    }
    let path = pkg.expect("usage: height-probe PKG [--csv OUT] [--old-cars] [--top N]");
    let t0 = std::time::Instant::now();
    let pkg = Arc::new(
        WorldPackage::from_bytes(&std::fs::read(&path).expect("package")).expect("a package"),
    );
    let graph = pkg.graph.clone().expect("a road graph");
    let streamed = ocw_render::package::PackageWorld::single(pkg.clone());
    let net = Arc::new(
        RoadNetwork::new(graph)
            .with_package_junctions(&pkg)
            .with_traffic_of(&pkg),
    );
    let probe = Probe {
        net: net.clone(),
        ground: streamed.ground(),
        pavement: streamed.pavement(),
        old_cars,
        size: f64::from(pkg.tile_size_m),
        rig: ocw_assets::shipped::bike_rig(ProfileId::default()),
        _p: std::marker::PhantomData,
    };
    let pj = PackageJunctions::new(&pkg);
    let size = probe.size;
    let mut by_tile: HashMap<TileKey, BTreeSet<usize>> = HashMap::new();
    let mut km = 0.0;
    for (i, e) in net.graph().edges.iter().enumerate() {
        if e.is_tombstone() || e.points.len() < 2 {
            continue;
        }
        km += e.length_m() / 1000.0;
        let g = net.geometry(i);
        // The tiles of the edge and of the roads it leads into.
        for p in &g.points {
            by_tile
                .entry(TileKey::containing([p[0], p[2]], size))
                .or_default()
                .insert(i);
        }
        for p in [g.points[0], *g.points.last().expect("points")] {
            for (dx, dz) in [(-NEAR_M, 0.0), (NEAR_M, 0.0), (0.0, -NEAR_M), (0.0, NEAR_M)] {
                by_tile
                    .entry(TileKey::containing([p[0] + dx, p[2] + dz], size))
                    .or_default()
                    .insert(i);
            }
        }
    }
    println!(
        "{path}: {km:.0} km of roads, {} tiles, loaded in {:.0} s",
        pkg.tiles.len(),
        t0.elapsed().as_secs_f64()
    );
    if !spots.is_empty() {
        for at in spots {
            probe.dump(&pkg, pj.as_ref(), at);
        }
        return;
    }
    // The profiles' own steps: an interval whose height is off its
    // neighbours' grades by more than BUMP_M, short last ones on their own.
    let (mut short, mut inner, mut far) = (0, 0, Vec::new());
    for (i, e) in net.graph().edges.iter().enumerate() {
        use ocw_world::graph::RoadClass as C;
        let (n, len) = (e.profile.len(), e.length_m());
        if n < 3 || matches!(e.class, C::Path | C::Track | C::Cycleway) {
            continue;
        }
        let at = |k: usize| (k as f64 * ocw_world::graph::PROFILE_STEP_M).min(len);
        let grade = |k: usize| (e.profile[k + 1] - e.profile[k]) / (at(k + 1) - at(k)).max(1e-9);
        for k in 0..n - 1 {
            let run = at(k + 1) - at(k);
            let off = |o: usize| (grade(k) - grade(o)) * run;
            let step = match (k.checked_sub(1), k + 2 < n) {
                (Some(a), true) if off(a) * off(k + 1) > 0.0 => off(a).abs().min(off(k + 1).abs()),
                (Some(a), false) if run < 2.5 => off(a).abs(),
                _ => 0.0,
            };
            if step > BUMP_M {
                *(if run < 2.5 { &mut short } else { &mut inner }) += 1;
                far.push((step, i, run, grade(k)));
            }
        }
    }
    far.sort_by(|a, b| b.0.total_cmp(&a.0));
    println!("profile steps on roads: {short} in a short last interval, {inner} elsewhere; worst:");
    for (step, i, run, g) in far.iter().take(12) {
        println!(
            "    {step:.3} m on edge {i}, {run:.2} m long, grade {:.0} %",
            g * 100.0
        );
    }
    let mut rows: BTreeMap<i32, Vec<TileKey>> = BTreeMap::new();
    for k in pkg.tiles.keys() {
        rows.entry(k.z).or_default().push(*k);
    }
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    let mut meshed: HashMap<TileKey, TileRoads> = HashMap::new();
    let mut hits: Vec<Hit> = Vec::new();
    for (&z, keys) in &rows {
        meshed.retain(|k, _| k.z >= z - 1);
        let need: Vec<TileKey> = pkg
            .tiles
            .keys()
            .filter(|k| (k.z - z).abs() <= 1 && !meshed.contains_key(k))
            .copied()
            .collect();
        for (k, m) in on_cores(&need, workers, |k| (*k, tile_roads(&pkg, pj.as_ref(), *k))) {
            meshed.insert(k, m);
        }
        let found = on_cores(keys, workers, |k| {
            let near = Near(
                (-1..=1)
                    .flat_map(|dz| (-1..=1).map(move |dx| (dx, dz)))
                    .filter_map(|(dx, dz)| {
                        meshed.get(&TileKey {
                            x: k.x + dx,
                            z: k.z + dz,
                        })
                    })
                    .map(|t| &t.index)
                    .collect(),
            );
            let mut out = Vec::new();
            for &e in by_tile.get(k).into_iter().flatten() {
                for forward in [true, false] {
                    if net.edge(e).oneway.allows(forward) {
                        probe.walk(&near, *k, e, forward, &mut out);
                    }
                }
            }
            out
        });
        hits.extend(found.into_iter().flatten());
    }
    // One place counted once, whatever the ways through it.
    let mut places: BTreeMap<(What, &str, i64, i64), &Hit> = BTreeMap::new();
    for h in &hits {
        let k = (
            h.what,
            h.class,
            (h.at[0] / 10.0).floor() as i64,
            (h.at[1] / 10.0).floor() as i64,
        );
        let e = places.entry(k).or_insert(h);
        if h.size.abs() > e.size.abs() {
            *e = h;
        }
    }
    let mut by_cause: BTreeMap<(What, &str), BTreeMap<&str, Vec<&Hit>>> = BTreeMap::new();
    for h in places.values() {
        by_cause
            .entry((h.what, h.class))
            .or_default()
            .entry(&h.cause)
            .or_default()
            .push(h);
    }
    for ((what, class), causes) in &by_cause {
        let n: usize = causes.values().map(Vec::len).sum();
        let all = || causes.values().flatten();
        let over = |m: f64| all().filter(|h| h.size.abs() > m).count();
        let on_roads = all().filter(|h| h.road).count();
        let far = all().filter(|h| h.road && h.size.abs() > 0.1).count();
        println!(
            "\n{what:?} {class}: {n} places ({:.2} per km; over 10 cm {}, over 20 cm {}); on roads (no paths, tracks) {on_roads}, over 10 cm {far}",
            n as f64 / km,
            over(0.1),
            over(0.2),
        );
        for (cause, v) in causes {
            let mut v = v.clone();
            v.sort_by(|a, b| b.size.abs().total_cmp(&a.size.abs()));
            let over = |m: f64| v.iter().filter(|h| h.size.abs() > m).count();
            println!(
                "  {cause}: {} (over 10 cm {}, over 20 cm {}); worst:",
                v.len(),
                over(0.1),
                over(0.2)
            );
            for h in v.iter().take(top) {
                let ll = pkg.projection().unproject(h.at);
                println!(
                    "    {:+.3} at x {:.1} z {:.1} ({:.6}, {:.6}) edge {} {:?}",
                    h.size,
                    h.at[0],
                    h.at[1],
                    ll.0,
                    ll.1,
                    h.edge,
                    net.edge(h.edge).class
                );
            }
        }
    }
    if let Some(f) = csv {
        let mut w = std::io::BufWriter::new(std::fs::File::create(f).expect("csv"));
        writeln!(w, "what,class,size,x,z,edge,road,cause").expect("csv");
        for h in places.values() {
            writeln!(
                w,
                "{:?},{},{:.4},{:.2},{:.2},{},{},\"{}\"",
                h.what, h.class, h.size, h.at[0], h.at[1], h.edge, h.road, h.cause
            )
            .expect("csv");
        }
    }
    println!("done in {:.0} s", t0.elapsed().as_secs_f64());
}

/// `f` on every item on up to `workers` threads, taken one by one.
fn on_cores<T: Sync, R: Send>(items: &[T], workers: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out: Vec<(usize, R)> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut v = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(x) = items.get(i) else { break v };
                        v.push((i, f(x)));
                    }
                })
            })
            .collect();
        hs.into_iter()
            .flat_map(|h| h.join().expect("a worker"))
            .collect()
    });
    out.sort_by_key(|x| x.0);
    out.into_iter().map(|x| x.1).collect()
}
