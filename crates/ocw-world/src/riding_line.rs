//! The default riding line across the road (spec 5.2.1 *Riding line*,
//! decided 2026-11-28: "on a two lane road ride in the middle of the
//! (right) side of the road, where the traffic rides on that side. if it
//! is a smaller road, ride still a bit off center, towards the main
//! traffic side").
//!
//! Autodrive, every bot and the start formation hold a lateral offset
//! *from this line*; the line itself is a pure function of the road under
//! the rider, so the server, the client's prediction and every bot agree
//! (spec 6.1). It only reads what every client has: the road graph's
//! width, class and one-way restriction for bicycles, and the driving
//! side of the world ([`crate::RoadNetwork::keep_left`]) – not the road
//! traffic's `TRFC` section, which the browser does not load.
//!
//! The rules, for right-hand traffic (mirrored for left-hand traffic):
//!
//! | road | line (m right of the centreline) |
//! |---|---|
//! | two-way, ≥ 5.5 m (two lanes or more) | the centre of the outermost (kerb) lane of the own direction: `w/2 − lane/2`, lanes per direction `max(1, ⌊(w/2) / 3.25 m⌋)` (7 m: 1.75 m; 14 m: 5.25 m) |
//! | two-way, under 5.5 m (no centre line, single track) | [`NARROW_SHARE`] of the half width (4 m: 0.6 m) |
//! | one-way (also roundabouts), two lanes or more (`⌊w / 3.25 m⌋ ≥ 2`) | the centre of the rightmost lane |
//! | one-way, one lane | [`NARROW_SHARE`] of the half width: right of centre, cars pass on the left |
//! | two-way cycle path / shared path | the centre of the right half (`w/4`) |
//! | one-way cycle path | the centre |
//! | no road (off the road, the terrain) | 0 |
//!
//! Every line stays out of the edge zone: at most [`EDGE_ZONE_M`] inside
//! the lateral limit (`w/2 − 0.6 m`). The line used is smoothed along the
//! road ([`riding_line`]): a triangular average over ±[`SMOOTH_M`] centred
//! [`LOOKAHEAD_M`] ahead, so a change of width or road type at a junction
//! eases over the ~30 m before it instead of jumping, and the rider is on
//! a narrower road's line by the time it begins (never beyond the road
//! under the wheels: the line is held within this road's edge zone).
//!
//! Where a "Road closed" barrier stands on the road (spec 18D / 18L, a
//! live closure's entry) the line goes through the gap in its middle
//! ([`crate::closure_gates`], [`Track::line_gate`]).

use crate::graph::{Edge, Oneway, RoadClass};
use crate::track::Track;

/// The rider stays this far inside the road edge (m; the same as
/// `ocw_sim::physics::EDGE_MARGIN_M`, which is defined by it).
pub const EDGE_MARGIN_M: f64 = 0.6;
/// The line keeps this much room to the lateral limit (m): never into
/// the edge zone where the rider would scrape.
pub const EDGE_ZONE_M: f64 = 0.3;
/// Two-way roads at least this wide have two lanes (m; the width from
/// which a main road gets a centre line, `road_dress`).
pub const TWO_LANE_MIN_WIDTH_M: f64 = crate::road_dress::CENTRE_LINE_MIN_WIDTH_M as f64;
/// The width of one lane when counting the lanes of a wide road (m).
pub const LANE_WIDTH_M: f64 = 3.25;
/// On narrow roads and single-lane one-ways the line is this share of
/// the half width towards the driving side (0.3: 4 m → 0.6 m).
pub const NARROW_SHARE: f64 = 0.3;
/// The line is averaged over this far before and after its centre (m) …
pub const SMOOTH_M: f64 = 15.0;
/// … which is this far ahead of the rider (m): the change is done 5 m
/// before the road changes.
pub const LOOKAHEAD_M: f64 = 20.0;
/// … in steps of this (m).
pub const SMOOTH_STEP_M: f64 = 1.0;

/// What kind of way the rider is on, for the line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WayKind {
    /// A road for motor traffic (any class but cycle ways and paths).
    Road {
        /// One-way in the riding direction (`oneway`, roundabouts).
        one_way: bool,
    },
    /// A cycle way or a path.
    CyclePath {
        /// Rideable both ways.
        two_way: bool,
    },
    /// Off the road: no line.
    None,
}

/// The road under a rider, as the line needs it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoadLayout {
    pub width_m: f64,
    /// What a wall beside the road takes off its [left, right] edge (m;
    /// spec 4.8.6): its lanes lie across what is left.
    pub cut_m: [f64; 2],
    pub kind: WayKind,
    /// Left-hand traffic (UK, Japan …): the line mirrors to the left.
    pub keep_left: bool,
}

impl RoadLayout {
    /// A two-way road of `width_m` in right-hand traffic (routes without
    /// a package).
    pub fn two_way(width_m: f64) -> Self {
        Self {
            width_m,
            cut_m: [0.0; 2],
            kind: WayKind::Road { one_way: false },
            keep_left: false,
        }
    }

    /// A graph edge ridden `forward` (from `from` to `to`) or back.
    pub fn of_edge(e: &Edge, keep_left: bool) -> Self {
        let kind = match e.class {
            RoadClass::Cycleway | RoadClass::Path => WayKind::CyclePath {
                two_way: e.oneway == Oneway::No,
            },
            _ => WayKind::Road {
                one_way: e.oneway != Oneway::No,
            },
        };
        Self {
            width_m: e.width_m,
            cut_m: [0.0; 2],
            kind,
            keep_left,
        }
    }

    /// The width that is drawn and ridden (m).
    fn drawn_m(&self) -> f64 {
        (self.width_m - self.cut_m[0] - self.cut_m[1]).max(0.0)
    }

    /// The middle of the drawn road, right of the centreline (m).
    pub fn mid(&self) -> f64 {
        (self.cut_m[0] - self.cut_m[1]) / 2.0
    }

    /// The farthest any line goes from the middle ([`Self::mid`], the
    /// centreline of a whole road) here (m): the lateral limit less
    /// [`EDGE_ZONE_M`].
    pub fn cap(&self) -> f64 {
        ((self.drawn_m() / 2.0 - EDGE_MARGIN_M).max(0.0) - EDGE_ZONE_M).max(0.0)
    }

    /// The line here (m from the centreline, positive = right), before
    /// smoothing.
    pub fn line(&self) -> f64 {
        // The lanes as the whole road has them, across the drawn width.
        let full = self.width_m.max(0.0);
        let w = self.drawn_m();
        let half = w / 2.0;
        let cap = self.cap();
        let right = match self.kind {
            WayKind::None => 0.0,
            WayKind::CyclePath { two_way: true } => w / 4.0,
            WayKind::CyclePath { two_way: false } => 0.0,
            WayKind::Road { one_way: true } => {
                let lanes = (full / LANE_WIDTH_M).floor();
                if lanes >= 2.0 {
                    half - w / lanes / 2.0
                } else {
                    NARROW_SHARE * half
                }
            }
            WayKind::Road { one_way: false } => {
                if full >= TWO_LANE_MIN_WIDTH_M {
                    let per_side = (full / 2.0 / LANE_WIDTH_M).floor().max(1.0);
                    half - half / per_side / 2.0
                } else {
                    NARROW_SHARE * half
                }
            }
        };
        let line = right.min(cap);
        self.mid() + if self.keep_left { -line } else { line }
    }
}

/// The easing window: every [`SMOOTH_STEP_M`] over ±[`SMOOTH_M`].
const N: i32 = (SMOOTH_M / SMOOTH_STEP_M) as i32;
pub(crate) const WINDOW: usize = 2 * N as usize + 1;

/// The lines over an easing window averaged with triangular weights.
pub(crate) fn eased(lines: &[f64; WINDOW]) -> f64 {
    let (mut sum, mut weights) = (0.0, 0.0);
    for (k, line) in (-N..=N).zip(lines) {
        let w = f64::from(N + 1 - k.abs());
        sum += w * line;
        weights += w;
    }
    sum / weights
}

/// The riding line at `distance` on `track` (m from the centreline,
/// positive = right): [`Track::line_layout`]'s line, averaged with
/// triangular weights over ±[`SMOOTH_M`] around [`LOOKAHEAD_M`] ahead so
/// it eases into changes of the road, held within the edge zone of the
/// road at `distance`. Pure: the server and the client's prediction get
/// the same.
pub fn riding_line(track: &dyn Track, distance: f64) -> f64 {
    let here = track.line_layout(distance);
    if here.kind == WayKind::None {
        return 0.0;
    }
    let centre = distance + LOOKAHEAD_M;
    let place = |k: i32| centre + f64::from(k) * SMOOTH_STEP_M;
    let smooth = track.eased_line(place(-N), place(N)).unwrap_or_else(|| {
        let (mut at, mut lines) = ([0.0; WINDOW], [0.0; WINDOW]);
        for (k, at) in (-N..=N).zip(&mut at) {
            *at = place(k);
        }
        track.lines_at(&at, &mut lines);
        eased(&lines)
    });
    let (cap, mid) = (here.cap(), here.mid());
    let line = smooth.clamp(mid - cap, mid + cap);
    // Through the gap of a "Road closed" barrier on the road (spec 18D /
    // 18L, [`crate::closure_gates`]).
    match track.line_gate(distance) {
        Some(g) => g.apply(distance, line).clamp(mid - cap, mid + cap),
        None => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Route;

    fn road(w: f64, one_way: bool) -> RoadLayout {
        RoadLayout {
            width_m: w,
            cut_m: [0.0; 2],
            kind: WayKind::Road { one_way },
            keep_left: false,
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn two_lane_roads_ride_the_middle_of_the_right_lane() {
        assert!(close(road(7.0, false).line(), 1.75));
        assert!(close(road(6.0, false).line(), 1.5));
        assert!(close(road(5.5, false).line(), 1.375));
        // Four lanes: the kerb lane, not the overtaking lane.
        assert!(close(road(14.0, false).line(), 5.25));
        // 10 m: still one lane each way (5 m halves).
        assert!(close(road(10.0, false).line(), 2.5));
    }

    #[test]
    fn narrow_roads_ride_a_bit_right_of_centre() {
        assert!(close(road(4.0, false).line(), 0.6));
        assert!(close(road(5.0, false).line(), 0.75));
        let l = road(3.0, false).line();
        assert!(close(l, 0.45), "{l}");
        // Never into the edge zone: 2 m wide, limit 0.4, cap 0.1.
        assert!(close(road(2.0, false).line(), 0.1));
        assert_eq!(road(1.0, false).line(), 0.0);
    }

    #[test]
    fn one_way_roads_keep_right() {
        // One lane: right of centre.
        assert!(close(road(4.0, true).line(), 0.6));
        assert!(close(road(6.0, true).line(), 0.9));
        // Two lanes: the right one.
        assert!(close(road(7.0, true).line(), 1.75));
        // Three lanes on 10 m: the rightmost of three.
        let l = road(10.0, true).line();
        assert!(close(l, 5.0 - 10.0 / 3.0 / 2.0), "{l}");
    }

    #[test]
    fn cycle_paths_two_way_right_half_one_way_centre() {
        let path = |w: f64, two_way: bool| RoadLayout {
            width_m: w,
            cut_m: [0.0; 2],
            kind: WayKind::CyclePath { two_way },
            keep_left: false,
        };
        assert!(close(path(4.0, true).line(), 1.0));
        assert!(close(path(5.0, true).line(), 1.25));
        // 3 m: the right half's centre (0.75) is capped at 0.6.
        assert!(close(path(3.0, true).line(), 0.6));
        // 2.5 m: the right half's centre 0.625 is in the edge zone (limit
        // 0.65): capped at 0.35.
        assert!(close(path(2.5, true).line(), 0.35));
        assert_eq!(path(3.0, false).line(), 0.0);
        assert!(close(path(1.8, true).line(), 0.0));
    }

    #[test]
    fn left_hand_traffic_mirrors_every_rule() {
        for (w, one) in [
            (7.0, false),
            (4.0, false),
            (14.0, false),
            (7.0, true),
            (4.0, true),
        ] {
            let r = road(w, one);
            let l = RoadLayout {
                keep_left: true,
                ..r
            };
            assert!(r.line() > 0.0);
            assert!(close(l.line(), -r.line()), "{w} {one}");
        }
    }

    #[test]
    fn edges_by_class_and_oneway() {
        let mut e = Edge {
            id: crate::graph::EdgeId(1),
            from: crate::graph::VertexId(0),
            to: crate::graph::VertexId(1),
            points: vec![[0.0, 0.0], [100.0, 0.0]],
            class: RoadClass::Secondary,
            name: None,
            width_m: 7.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: 1,
            profile: Vec::new(),
        };
        assert_eq!(
            RoadLayout::of_edge(&e, false).kind,
            WayKind::Road { one_way: false }
        );
        e.oneway = Oneway::Backward;
        assert_eq!(
            RoadLayout::of_edge(&e, false).kind,
            WayKind::Road { one_way: true }
        );
        e.class = RoadClass::Cycleway;
        assert_eq!(
            RoadLayout::of_edge(&e, true).kind,
            WayKind::CyclePath { two_way: false }
        );
        assert!(RoadLayout::of_edge(&e, true).keep_left);
    }

    #[test]
    fn a_route_rides_the_right_lane_of_its_width() {
        let r = Route::test_hills();
        assert!(close(riding_line(&r, 100.0), 1.75));
    }

    /// A track whose road narrows from 7 m to 4 m at 100 m.
    struct Narrowing;
    impl Track for Narrowing {
        fn sample(&self, d: f64) -> crate::RoutePoint {
            crate::RoutePoint {
                position: [d, 0.0, 0.0],
                direction: [1.0, 0.0],
                grade: 0.0,
            }
        }
        fn curvature(&self, _: f64) -> f64 {
            0.0
        }
        fn surface_at(&self, _: f64) -> crate::Surface {
            crate::Surface::Asphalt
        }
        fn road_width_at(&self, d: f64) -> f64 {
            if d < 100.0 { 7.0 } else { 4.0 }
        }
    }

    #[test]
    fn the_line_eases_across_a_change_of_road() {
        let t = Narrowing;
        assert!(close(riding_line(&t, 50.0), 1.75));
        assert!(close(riding_line(&t, 150.0), 0.6));
        // Monotone, and no step bigger than a few cm per 10 cm.
        let mut last = riding_line(&t, 60.0);
        let mut biggest: f64 = 0.0;
        for i in 1..=600 {
            let d = 60.0 + f64::from(i) * 0.1;
            let l = riding_line(&t, d);
            assert!(l <= last + 1e-12, "at {d}");
            biggest = biggest.max(last - l);
            last = l;
        }
        assert!(biggest < 0.12, "largest step {biggest}");
        // The change happens on the 30 m before the narrowing: halfway 20 m
        // before it, done 5 m before.
        let mid = riding_line(&t, 80.0);
        assert!(mid > 0.6 && mid < 1.75, "{mid}");
        assert!(close(riding_line(&t, 64.9), 1.75));
        assert!(close(riding_line(&t, 95.0), 0.6));
    }

    /// A track whose road widens from 4 m to 7 m at 100 m.
    struct Widening;
    impl Track for Widening {
        fn sample(&self, d: f64) -> crate::RoutePoint {
            Narrowing.sample(d)
        }
        fn curvature(&self, _: f64) -> f64 {
            0.0
        }
        fn surface_at(&self, _: f64) -> crate::Surface {
            crate::Surface::Asphalt
        }
        fn road_width_at(&self, d: f64) -> f64 {
            if d < 100.0 { 4.0 } else { 7.0 }
        }
    }

    #[test]
    fn the_line_stays_on_the_narrow_road_until_it_widens() {
        let t = Widening;
        let cap = RoadLayout::two_way(4.0).cap();
        for i in 0..1000 {
            let d = f64::from(i) * 0.1;
            assert!(riding_line(&t, d) <= cap + 1e-12, "at {d}");
        }
        assert!(close(riding_line(&t, 99.9), cap));
        assert!(riding_line(&t, 100.0) > cap);
        assert!(close(riding_line(&t, 120.0), 1.75));
    }
}
