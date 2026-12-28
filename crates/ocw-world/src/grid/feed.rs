//! Which graph blocks a ride holds (spec 4.7.5 E2: dropping blocks and the
//! server's block feed): the blocks near the riders and along a route's
//! corridor ahead are loaded, those no rider has been near for a while are
//! dropped, and a room may bound how far its riders spread (W5 (c)).
//!
//! The same rules for the browser's lean ride, the desktop and the game
//! server ([`BlockFeed::plan`]); pure and wasm-safe – the caller fetches
//! the blocks asked for and applies the drops to its
//! [`super::part::GraphPart`].
//!
//! - **Load:** every block within [`KEEP_REACH_M`] of a rider or of a
//!   point of the route's corridor ahead, nearest to a rider first.
//! - **Drop:** a loaded block no rider has been within [`DROP_REACH_M`] of
//!   for [`DROP_AFTER_S`]; never a *pinned* block (one a rider's path, a
//!   route's plan or the start is on).
//! - **Memory bound:** at most `max_blocks` loaded ([`BROWSER_MAX_BLOCKS`],
//!   [`DESKTOP_MAX_BLOCKS`], [`SERVER_MAX_BLOCKS`]): above it the blocks
//!   farthest from every rider are dropped early (never a pinned one, never
//!   one within the keep reach), and the blocks asked for are cut to fit.
//! - **The room's bound (W5 (c)):** a free-ride room loads no block
//!   farther than [`FREE_RIDE_BOUND_M`] from its start, a route room none
//!   farther than [`ROUTE_CORRIDOR_M`] from its route: a rider who rides
//!   out meets the end of the loaded roads (a U-turn at the boundary) and
//!   [`RoomBound::allows`] says "too far from this room's riders".

use std::collections::{BTreeMap, BTreeSet};

use super::GridBlock;
use crate::geo::UtmFrame;

/// Blocks within this distance (m) of a rider, or of the route corridor
/// ahead, are loaded (a block is 8 km: the rider is minutes from its
/// border; spec 4.7.5 *The server (E2)*).
pub const KEEP_REACH_M: f64 = 4000.0;
/// A block no rider has been within this distance (m) of …
pub const DROP_REACH_M: f64 = 10_000.0;
/// … for this long (s) is dropped.
pub const DROP_AFTER_S: f64 = 120.0;
/// A browser has a block at least this long before the rider reaches it at
/// the speed ridden (s; [`KEEP_REACH_M`] at 60 km/h) …
pub const BROWSER_AHEAD_S: f64 = 240.0;
/// … and those within this distance (m) in any case: more than its map
/// shows at the widest zoom (about 2.1 km).
pub const BROWSER_KEEP_MIN_M: f64 = 2500.0;
/// The browser drops a block nobody was within this distance of (m): each
/// takes up to 40 MB of a phone's page (spec 10G *Where a phone's memory
/// goes*); one ridden back to comes from the page's own store.
pub const BROWSER_DROP_REACH_M: f64 = 5000.0;
/// The most blocks a browser holds (current, ahead, behind; spec 4.7.5:
/// 4 – 6 blocks).
pub const BROWSER_MAX_BLOCKS: usize = 6;
/// The most blocks the desktop holds (a 200 km ride within 2 GB).
pub const DESKTOP_MAX_BLOCKS: usize = 16;
/// The most blocks a game server holds for one room (about 8 clusters of
/// 3 × 3 blocks of 8 km, W5).
pub const SERVER_MAX_BLOCKS: usize = 72;
/// W5 (c): how far from its start a free-ride room's riders may ride (m).
pub const FREE_RIDE_BOUND_M: f64 = 150_000.0;
/// What both apps show a rider beyond the room's bound (spec 4.7.5 E2
/// part 2: the server's `RoomBoundNotice`).
pub const TOO_FAR_TEXT: &str = "Too far from this room's riders – start a ride of your own";
/// W5 (c): how far from its route a route room's riders may ride (m) –
/// the blocks of the route's corridor.
pub const ROUTE_CORRIDOR_M: f64 = KEEP_REACH_M;

/// How far a room's riders may spread (spec 4.7.5 W5 (c)); places are the
/// ride frame's metres (x, z).
#[derive(Debug, Clone, PartialEq, Default)]
pub enum RoomBound {
    /// No bound (a ride of one's own, a whole zone).
    #[default]
    None,
    /// A free-ride room: within `radius_m` of its start.
    Radius { centre: [f64; 2], radius_m: f64 },
    /// A route room: within `half_width_m` of its route (points every few
    /// hundred metres or closer).
    Corridor {
        points: Vec<[f64; 2]>,
        half_width_m: f64,
    },
}

impl RoomBound {
    /// A free-ride room's bound around `start` ([`FREE_RIDE_BOUND_M`]).
    pub fn free_ride(start: [f64; 2]) -> Self {
        Self::Radius {
            centre: start,
            radius_m: FREE_RIDE_BOUND_M,
        }
    }

    /// A route room's bound along `points` ([`ROUTE_CORRIDOR_M`]).
    pub fn route(points: Vec<[f64; 2]>) -> Self {
        Self::Corridor {
            points,
            half_width_m: ROUTE_CORRIDOR_M,
        }
    }

    /// Whether a rider at `p` is within the room's bound (`false`: "too
    /// far from this room's riders – start a ride of your own").
    pub fn allows(&self, p: [f64; 2]) -> bool {
        match self {
            Self::None => true,
            Self::Radius { centre, radius_m } => dist(*centre, p) <= *radius_m,
            Self::Corridor {
                points,
                half_width_m,
            } => polyline_distance(points, p) <= *half_width_m,
        }
    }

    /// How far `p` lies beyond the bound (m; 0 within it).
    pub fn beyond_m(&self, p: [f64; 2]) -> f64 {
        match self {
            Self::None => 0.0,
            Self::Radius { centre, radius_m } => (dist(*centre, p) - radius_m).max(0.0),
            Self::Corridor {
                points,
                half_width_m,
            } => {
                let d = polyline_distance(points, p);
                if d.is_finite() {
                    (d - half_width_m).max(0.0)
                } else {
                    0.0
                }
            }
        }
    }

    /// Whether any of the box `lo`–`hi` lies within the bound (a block
    /// outside it is never loaded).
    pub fn allows_rect(&self, lo: [f64; 2], hi: [f64; 2]) -> bool {
        match self {
            Self::None => true,
            Self::Radius { centre, radius_m } => rect_distance(lo, hi, *centre) <= *radius_m,
            Self::Corridor {
                points,
                half_width_m,
            } => {
                // A point of the route within reach of the box, or a
                // stretch crossing it (points closer than the reach).
                points
                    .iter()
                    .any(|p| rect_distance(lo, hi, *p) <= *half_width_m)
                    || points.windows(2).any(|w| {
                        let mid = [(w[0][0] + w[1][0]) * 0.5, (w[0][1] + w[1][1]) * 0.5];
                        rect_distance(lo, hi, mid) <= *half_width_m
                    })
            }
        }
    }
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Distance from `p` to the box `lo`–`hi` (0 inside).
pub fn rect_distance(lo: [f64; 2], hi: [f64; 2], p: [f64; 2]) -> f64 {
    let dx = (lo[0] - p[0]).max(p[0] - hi[0]).max(0.0);
    let dz = (lo[1] - p[1]).max(p[1] - hi[1]).max(0.0);
    dx.hypot(dz)
}

/// Distance from `p` to the polyline `points` (infinite without points).
pub fn polyline_distance(points: &[[f64; 2]], p: [f64; 2]) -> f64 {
    match points {
        [] => f64::INFINITY,
        [a] => dist(*a, p),
        _ => points
            .windows(2)
            .map(|w| {
                let (a, b) = (w[0], w[1]);
                let d = [b[0] - a[0], b[1] - a[1]];
                let l2 = d[0] * d[0] + d[1] * d[1];
                let t = if l2 > 0.0 {
                    (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                dist([a[0] + t * d[0], a[1] + t * d[1]], p)
            })
            .fold(f64::INFINITY, f64::min),
    }
}

/// What to do now: the blocks to fetch (nearest to a rider first) and
/// those to drop.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FeedPlan {
    pub want: Vec<GridBlock>,
    pub drop: Vec<GridBlock>,
}

/// The block rules of one ride or room (see the module).
#[derive(Debug, Clone)]
pub struct BlockFeed {
    pub keep_reach_m: f64,
    pub drop_reach_m: f64,
    pub drop_after_s: f64,
    pub max_blocks: usize,
    pub bound: RoomBound,
    /// Per loaded block: when a rider was last within the drop reach (s).
    seen: BTreeMap<GridBlock, f64>,
}

impl BlockFeed {
    /// The rules with at most `max_blocks` loaded.
    pub fn new(max_blocks: usize) -> Self {
        Self {
            keep_reach_m: KEEP_REACH_M,
            drop_reach_m: DROP_REACH_M,
            drop_after_s: DROP_AFTER_S,
            max_blocks: max_blocks.max(1),
            bound: RoomBound::None,
            seen: BTreeMap::new(),
        }
    }

    /// The browser's rules ([`BROWSER_KEEP_MIN_M`], [`BROWSER_DROP_REACH_M`]).
    pub fn browser(max_blocks: usize) -> Self {
        Self {
            keep_reach_m: BROWSER_KEEP_MIN_M,
            drop_reach_m: BROWSER_DROP_REACH_M,
            ..Self::new(max_blocks)
        }
    }

    /// The reach for a rider at `speed_mps`: [`BROWSER_AHEAD_S`] of the way,
    /// between [`BROWSER_KEEP_MIN_M`] and [`KEEP_REACH_M`].
    pub fn keep_ahead(&mut self, speed_mps: f64) {
        self.keep_reach_m = (speed_mps * BROWSER_AHEAD_S).clamp(BROWSER_KEEP_MIN_M, KEEP_REACH_M);
    }

    /// The same rules with the room's bound.
    pub fn with_bound(mut self, bound: RoomBound) -> Self {
        self.bound = bound;
        self
    }

    /// The plan at `now_s`: `zone` the zone's blocks, `loaded` those held
    /// (and asked for: they count as held), `riders` where the riders are,
    /// `ahead` the route corridor's points ahead of them (empty in free
    /// ride), `pinned` the blocks that must stay.
    #[allow(clippy::too_many_arguments)]
    pub fn plan(
        &mut self,
        now_s: f64,
        frame: &UtmFrame,
        zone: &[GridBlock],
        loaded: &BTreeSet<GridBlock>,
        riders: &[[f64; 2]],
        ahead: &[[f64; 2]],
        pinned: &BTreeSet<GridBlock>,
    ) -> FeedPlan {
        let riders: Vec<[f64; 2]> = riders
            .iter()
            .copied()
            .filter(|p| p[0].is_finite() && p[1].is_finite())
            .collect();
        let near = |b: &GridBlock, pts: &[[f64; 2]]| -> f64 {
            let (lo, hi) = b.rect_in(frame);
            pts.iter()
                .map(|p| rect_distance(lo, hi, *p))
                .fold(f64::INFINITY, f64::min)
        };
        // When a rider was last near each loaded block.
        self.seen.retain(|b, _| loaded.contains(b));
        for b in loaded {
            let d = near(b, &riders);
            let t = self.seen.entry(*b).or_insert(now_s);
            if d <= self.drop_reach_m {
                *t = now_s;
            }
        }
        let keep = |b: &GridBlock| {
            near(b, &riders) <= self.keep_reach_m || near(b, ahead) <= self.keep_reach_m
        };
        // Wanted: within the keep reach, inside the bound, not held.
        let mut want: Vec<(f64, GridBlock)> = zone
            .iter()
            .filter(|b| !loaded.contains(b) && keep(b))
            .filter(|b| {
                let (lo, hi) = b.rect_in(frame);
                self.bound.allows_rect(lo, hi)
            })
            .map(|b| (near(b, &riders).min(near(b, ahead) + self.keep_reach_m), *b))
            .collect();
        want.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        // Dropped: nobody near for a while, not pinned.
        let mut drop: Vec<GridBlock> = loaded
            .iter()
            .filter(|b| !pinned.contains(b) && !keep(b))
            .filter(|b| now_s - self.seen.get(b).copied().unwrap_or(now_s) >= self.drop_after_s)
            .copied()
            .collect();
        // The memory bound: the farthest first.
        let held = loaded.len() - drop.len();
        if held + want.len() > self.max_blocks {
            let mut extra: Vec<(f64, GridBlock)> = loaded
                .iter()
                .filter(|b| !drop.contains(b) && !pinned.contains(b) && !keep(b))
                .map(|b| (near(b, &riders), *b))
                .collect();
            extra.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            let over = held + want.len() - self.max_blocks;
            drop.extend(extra.into_iter().take(over).map(|(_, b)| b));
        }
        let held = loaded.len() - drop.len();
        want.truncate(self.max_blocks.saturating_sub(held));
        for b in &drop {
            self.seen.remove(b);
        }
        FeedPlan {
            want: want.into_iter().map(|(_, b)| b).collect(),
            drop,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::UtmZone;

    fn frame() -> UtmFrame {
        UtmFrame {
            zone: UtmZone::parse("32N").unwrap(),
            easting0: 400_000.0,
            northing0: 5_400_000.0,
        }
    }

    /// A row of 8 km blocks east of the frame's origin.
    fn row(n: i32) -> Vec<GridBlock> {
        (0..n)
            .map(|i| GridBlock {
                zone: frame().zone,
                e_km: 400 + 8 * i,
                n_km: 5400,
                size: 8,
            })
            .collect()
    }

    /// Spec 4.7.5 E2: a rider riding east along a row of blocks – the
    /// blocks ahead come, those behind go once nobody was within 10 km for
    /// 2 minutes, never more than the bound.
    #[test]
    fn blocks_come_ahead_and_go_behind() {
        let zone = row(25);
        let f = frame();
        let mut feed = BlockFeed::new(BROWSER_MAX_BLOCKS);
        let mut loaded: BTreeSet<GridBlock> = BTreeSet::new();
        let mut most = 0;
        let mut dropped = 0;
        // 10 m/s for 5.5 hours, a plan every 3 s.
        let mut t = 0.0;
        while t < 19_800.0 {
            let x = 10.0 * t;
            let p = [x, -4000.0];
            let plan = feed.plan(t, &f, &zone, &loaded, &[p], &[], &BTreeSet::new());
            for b in &plan.drop {
                assert!(loaded.remove(b));
                let (lo, hi) = b.rect_in(&f);
                assert!(
                    rect_distance(lo, hi, p) > KEEP_REACH_M,
                    "{b:?} dropped near"
                );
                dropped += 1;
            }
            loaded.extend(plan.want);
            most = most.max(loaded.len());
            // The block under the rider is always there.
            assert!(
                loaded.iter().any(|b| {
                    let (lo, hi) = b.rect_in(&f);
                    rect_distance(lo, hi, p) == 0.0
                }),
                "{t}: no block under the rider at {x}"
            );
            t += 3.0;
        }
        assert!(most <= BROWSER_MAX_BLOCKS, "{most}");
        assert!(dropped >= 20, "the blocks behind went: {dropped}");
        assert!(loaded.len() <= 3, "{loaded:?}");
    }

    /// The browser's rules on the same ride (spec 10G *Where a phone's memory
    /// goes*): four minutes of road ahead at any speed, up to the others'
    /// 4 km, and the blocks behind go sooner – fewer are held.
    #[test]
    fn a_browser_holds_fewer_blocks_and_has_the_next_one_in_time() {
        let zone = row(12);
        let f = frame();
        for (v, reach) in [(3.0, 2500.0), (12.0, 2880.0), (20.0, 4000.0)] {
            let mut held = [0.0; 2];
            for (k, mut feed) in [
                BlockFeed::new(BROWSER_MAX_BLOCKS),
                BlockFeed::browser(BROWSER_MAX_BLOCKS),
            ]
            .into_iter()
            .enumerate()
            {
                let mut loaded: BTreeSet<GridBlock> = BTreeSet::new();
                let steps = (60_000.0 / v / 3.0) as usize;
                for i in 0..steps {
                    let t = 3.0 * i as f64;
                    let p = [v * t, -4000.0];
                    if k == 1 {
                        feed.keep_ahead(v);
                        assert_eq!(feed.keep_reach_m, reach);
                    }
                    let plan = feed.plan(t, &f, &zone, &loaded, &[p], &[], &BTreeSet::new());
                    for b in &plan.drop {
                        loaded.remove(b);
                    }
                    loaded.extend(plan.want);
                    held[k] += loaded.len() as f64 / steps as f64;
                    // The road of the next `reach` metres is there.
                    for x in [p[0], p[0] + reach - 1.0] {
                        assert!(
                            loaded.iter().any(|b| {
                                let (lo, hi) = b.rect_in(&f);
                                rect_distance(lo, hi, [x, p[1]]) == 0.0
                            }),
                            "{v} m/s, {t} s: no block at {x}"
                        );
                    }
                }
            }
            assert!(held[1] < 0.85 * held[0], "{v} m/s: {held:?}");
        }
    }

    /// A block nobody is near stays 2 minutes (a rider turning back finds
    /// it), and a pinned block never goes.
    #[test]
    fn a_block_waits_two_minutes_and_a_pinned_one_stays() {
        let zone = row(4);
        let f = frame();
        let mut feed = BlockFeed::new(DESKTOP_MAX_BLOCKS);
        let loaded: BTreeSet<GridBlock> = zone.iter().copied().collect();
        let far = [30_000.0, -4000.0];
        let none = BTreeSet::new();
        // At 0 s the rider is at the west end: block 0 seen.
        let p0 = feed.plan(0.0, &f, &zone, &loaded, &[[1000.0, -4000.0]], &[], &none);
        assert!(p0.drop.is_empty());
        // 60 s later far east: block 0 not near, but not 2 min yet.
        let p1 = feed.plan(60.0, &f, &zone, &loaded, &[far], &[], &none);
        assert!(p1.drop.is_empty(), "{p1:?}");
        // Blocks 0 and 1 (within 10 km at 0 s) are far now.
        let pin: BTreeSet<GridBlock> = [zone[0], zone[1]].into();
        let p2 = feed.plan(121.0, &f, &zone, &loaded, &[far], &[], &pin);
        assert!(p2.drop.is_empty(), "pinned: {p2:?}");
        let p3 = feed.plan(121.0, &f, &zone, &loaded, &[far], &[], &none);
        assert_eq!(p3.drop, vec![zone[0], zone[1]]);
    }

    /// A route's corridor ahead is loaded before the rider is near it.
    #[test]
    fn the_corridor_ahead_is_loaded() {
        let zone = row(6);
        let f = frame();
        let mut feed = BlockFeed::new(SERVER_MAX_BLOCKS);
        let ahead = [[20_000.0, -4000.0], [36_000.0, -4000.0]];
        let plan = feed.plan(
            0.0,
            &f,
            &zone,
            &BTreeSet::new(),
            &[[100.0, -4000.0]],
            &ahead,
            &BTreeSet::new(),
        );
        assert_eq!(plan.want[0], zone[0], "the rider's first");
        for i in [2, 4] {
            assert!(plan.want.contains(&zone[i]), "{i}: {plan:?}");
        }
    }

    /// W5 (c): a free-ride room loads nothing beyond 150 km of its start;
    /// a route room nothing beyond its corridor.
    #[test]
    fn a_room_loads_nothing_beyond_its_bound() {
        let zone = row(25);
        let f = frame();
        let mut feed = BlockFeed::new(SERVER_MAX_BLOCKS).with_bound(RoomBound::Radius {
            centre: [0.0, -4000.0],
            radius_m: 20_000.0,
        });
        let plan = feed.plan(
            0.0,
            &f,
            &zone,
            &BTreeSet::new(),
            &[[22_000.0, -4000.0]],
            &[],
            &BTreeSet::new(),
        );
        assert!(!plan.want.is_empty());
        for b in &plan.want {
            let (lo, _) = b.rect_in(&f);
            assert!(lo[0] <= 20_000.0, "{b:?} beyond the bound");
        }
        let free = RoomBound::free_ride([0.0, 0.0]);
        assert!(free.allows([149_000.0, 0.0]) && !free.allows([151_000.0, 0.0]));
        let route = RoomBound::route(vec![[0.0, 0.0], [50_000.0, 0.0]]);
        assert!(route.allows([25_000.0, 3_000.0]));
        assert!(!route.allows([25_000.0, 5_000.0]));
        assert!(route.allows_rect([24_000.0, 3_000.0], [26_000.0, 9_000.0]));
        assert!(!route.allows_rect([24_000.0, 5_000.0], [26_000.0, 9_000.0]));
    }
}
