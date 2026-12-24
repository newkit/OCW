//! Parked cars (spec 14 Phase 18, 18B *Vehicles*: "parked cars (static,
//! at the kerb outside the riding lane)").
//!
//! Static cars derived from the package alone – the same on the server
//! and on every client, with no network traffic: [`ParkedCars`] places
//! them per 250 m cell when first asked, from the network's `TRFC`
//! (`parking:left|right|both`, the old `parking:lane:*`; T2's
//! [`ocw_world::traffic::Parking`]) and its surface car parks
//! ([`ocw_world::traffic::ParkingArea`]), and a seed from the road
//! graph's fingerprint.
//!
//! - **Along the kerb:** in slots of the orientation (parallel 6 m,
//!   diagonal 3.4 m, perpendicular 2.6 m), each taken by the street's
//!   occupancy ([`occupancy`]: residential streets fuller than main
//!   roads), the gaps between them random from the seed; none within
//!   [`JUNCTION_GAP_M`] of a junction, [`STOP_GAP_M`] of a bus stop or
//!   10 m of a crossing or a signal, none on bridges and in tunnels. A
//!   residential or unclassified street in town without parking data gets
//!   cars at half the occupancy (the usual case: parking is mapped on few
//!   streets).
//! - **Never in a lane or on the riders' line:** each car stands so its
//!   inner side keeps [`LANE_CLEAR_M`] from the outermost traffic lane's
//!   widest vehicle (a bus) and at least [`RIDERS_CLEAR_M`] from the
//!   centreline riders ride on; where the kerb leaves no such room (a
//!   narrow street whose lanes fill it), the car moves onto the kerb, and
//!   where even that is too far from the road, the side gets none. It
//!   stays clear of every solid of the world (street lamps, bollards,
//!   trees, walls, buildings) and of every other road's carriageway.
//! - **On the ground, where one naturally would park** ([`super::stand`]):
//!   each car rests on the drawn ground under its four wheels, and a spot
//!   that is too steep, uneven, over a ditch or a bank, on a bridge or a
//!   junction surface gets none – first the car moves up to [`SHIFT_M`]
//!   towards the road, as far as the lane stays free ([`LANE_TIGHT_M`]).
//!   The ground comes with the world's tiles: a cell is placed again when
//!   a tile it stands on (or that tile's solids) comes or goes, so
//!   everyone who has the ground there has the same cars.
//! - **In car parks:** surface car parks (not multi-storey or
//!   underground ones) get rows of perpendicular spaces round their
//!   centre for their capacity, aligned with the road at their entrance,
//!   about half of them taken.
//! - **Obstacles:** cars never stand in a lane, so the traffic never
//!   meets them; for the riders they are solids ([`ParkedCars::solids`],
//!   12B's walls) where a rider leaves the carriageway (wild mode).

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

use ocw_world::RoadNetwork;
use ocw_world::graph::RoadClass;
use ocw_world::obstacles::{ObstacleKind, Shape, Solid};
use ocw_world::package::TileKey;
use ocw_world::traffic::{ParkingArea, ParkingKind, ParkingOrientation, ParkingPlace};

use super::routing::{key, unit_f};
use super::rules::VehicleClass;
use super::stand::{self, Refusal, Site, Stand, Strips, Wheels};
use crate::collide::WorldCache;

/// The cells cars are placed in (m).
pub const CELL_M: f64 = 250.0;
/// No car this close to the end of an edge (m: the junction, its corner).
pub const JUNCTION_GAP_M: f64 = 10.0;
/// No car this close to a bus stop on the edge (m).
pub const STOP_GAP_M: f64 = 20.0;
/// A car's inner side keeps this from the outermost lane's widest vehicle (m).
pub const LANE_CLEAR_M: f64 = 0.25;
/// … and at least this from the road's centreline (m): the riders' line.
pub const RIDERS_CLEAR_M: f64 = 1.5;
/// A car whose spot is no good moves up to this towards the road (m) …
pub const SHIFT_M: f64 = 1.0;
/// … in steps of this …
const SHIFT_STEP_M: f64 = 0.2;
/// … and keeps at least this from the lane's widest vehicle (m).
pub const LANE_TIGHT_M: f64 = 0.05;
/// A cell a rider comes near is placed bit by bit, [`SOLID_SPOTS`] a tick
/// (50 a second), and is ready before it is this close (m).
const READY_M: f64 = 20.0;
const SOLID_SPOTS: usize = 2;
/// The widest vehicle in a lane (m; half of a bus).
const LANE_HALF_W: f64 = 1.28;
/// A car's half length and width (m; the T6 cars).
pub const CAR_HALF: [f64; 2] = [2.25, 0.9];
/// A van's (m).
pub const VAN_HALF: [f64; 2] = [2.7, 1.0];
/// A parked car.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParkedCar {
    /// Unique among parked cars (the top bit set: never a moving vehicle's).
    pub id: u32,
    pub class: VehicleClass,
    pub look: u32,
    /// The ground under its centre (x, y, z; y as a road's profile, the
    /// drawn surface lies [`ocw_world::package::ROAD_LIFT_M`] above).
    pub pos: [f64; 3],
    /// The plane its four wheels stand on.
    pub stand: Stand,
    /// The way its front looks (unit x, z).
    pub heading: [f64; 2],
    /// Half its length and width (m).
    pub half: [f64; 2],
    /// The edge it parks at (`None`: in a car park), the side (+1 right of
    /// the edge's direction) and its centre's metres from the centreline.
    pub edge: Option<u32>,
    pub lateral: f64,
}

impl ParkedCar {
    /// The car's four corners (x, z).
    pub fn corners(&self) -> [[f64; 2]; 4] {
        let (h, r) = (self.heading, [-self.heading[1], self.heading[0]]);
        let [hl, hw] = self.half;
        let c = [self.pos[0], self.pos[2]];
        [(1.0, 1.0), (1.0, -1.0), (-1.0, -1.0), (-1.0, 1.0)].map(|(a, b)| {
            [
                c[0] + h[0] * hl * a + r[0] * hw * b,
                c[1] + h[1] * hl * a + r[1] * hw * b,
            ]
        })
    }

    /// The car as a solid (a wall along its length, its half width thick).
    pub fn solid(&self) -> Solid {
        let (h, [hl, hw]) = (self.heading, self.half);
        let c = [self.pos[0], self.pos[2]];
        Solid {
            shape: Shape::Segment {
                a: [c[0] - h[0] * (hl - hw), c[1] - h[1] * (hl - hw)],
                b: [c[0] + h[0] * (hl - hw), c[1] + h[1] * (hl - hw)],
                half: hw,
            },
            kind: ObstacleKind::ParkedCar,
            y: None,
            id: 0xCA20_0000_0000_0000 | u64::from(self.id),
        }
    }

    /// Whether point `p` (x, z) is within `margin` of the car.
    pub fn touches(&self, p: [f64; 2], margin: f64) -> bool {
        let d = [p[0] - self.pos[0], p[1] - self.pos[2]];
        let along = d[0] * self.heading[0] + d[1] * self.heading[1];
        let across = -d[0] * self.heading[1] + d[1] * self.heading[0];
        along.abs() <= self.half[0] + margin && across.abs() <= self.half[1] + margin
    }
}

/// The share of kerb slots taken by street class (tagged parking; half of
/// it where a town street's parking is not mapped).
pub fn occupancy(class: RoadClass) -> f64 {
    match class {
        RoadClass::Residential => 0.65,
        RoadClass::Unclassified | RoadClass::Service => 0.45,
        RoadClass::Tertiary => 0.5,
        RoadClass::Secondary => 0.4,
        RoadClass::Primary => 0.3,
        _ => 0.0,
    }
}

/// A cell of [`CELL_M`] (x, z index).
pub type Cell = (i32, i32);

/// A spot a car was meant for, and what became of it (the measurements).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    /// The car level on the road's height, as before it was set on the
    /// ground (spec 9.09).
    pub meant: ParkedCar,
    /// The car that stands there and how far it moved (m).
    pub stands: Result<(ParkedCar, f64), Refusal>,
}

/// A tile as a cell saw it: its ground there, its solids' version.
type TileState = (bool, u64);

/// The tiles a cell was placed on, as they were.
type Tiles = Vec<(TileKey, TileState)>;

/// A placed cell and the tiles it was placed on.
#[derive(Clone)]
struct Placed {
    cars: Arc<[ParkedCar]>,
    tiles: Tiles,
    /// The roads around it changed: its cars stand until it is placed
    /// again.
    stale: bool,
}

/// A spot of a cell before the car is set on the ground.
struct Slot {
    meant: ParkedCar,
    own: Option<usize>,
    /// Away from the road (unit), and how far towards it the car may move.
    out: [f64; 2],
    shift: f64,
}

/// A cell being placed, a few spots at a time.
struct Placing {
    slots: Vec<Slot>,
    next: usize,
    /// The cars, and whether each has its ground (one without keeps its
    /// place free of others, and comes with its tile).
    out: Vec<(ParkedCar, bool)>,
    strips: Strips,
    tiles: Tiles,
}

/// The parked cars of a world's network.
pub struct ParkedCars {
    net: Arc<RoadNetwork>,
    seed: u64,
    world: Mutex<WorldCache>,
    cells: Mutex<BTreeMap<Cell, Placed>>,
    /// The cells begun by [`Self::step`].
    placing: Mutex<BTreeMap<Cell, Placing>>,
    /// The car parks by the cell of their centre.
    parks: BTreeMap<Cell, Vec<ParkingArea>>,
}

impl std::fmt::Debug for ParkedCars {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParkedCars")
            .field("seed", &self.seed)
            .field("cells", &self.cells.lock().map_or(0, |c| c.len()))
            .finish()
    }
}

fn cell_of(p: [f64; 2]) -> (i32, i32) {
    (
        (p[0] / CELL_M).floor() as i32,
        (p[1] / CELL_M).floor() as i32,
    )
}

impl ParkedCars {
    /// The parked cars of `net` (`None`: its package has no traffic data,
    /// as route rides and old packages).
    pub fn new(net: Arc<RoadNetwork>) -> Option<Self> {
        let data = net.road_rules().data?;
        let mut parks: BTreeMap<Cell, Vec<ParkingArea>> = BTreeMap::new();
        for p in data.car_parks() {
            if p.kind == ParkingKind::Surface && p.capacity > 0 {
                parks
                    .entry(cell_of([f64::from(p.pos[0]), f64::from(p.pos[1])]))
                    .or_default()
                    .push(p.clone());
            }
        }
        Some(Self {
            seed: net.fingerprint() ^ 0x0BAD_CA25_0F00_0001,
            world: Mutex::new(WorldCache::new(net.obstacles().cloned())),
            cells: Mutex::new(BTreeMap::new()),
            placing: Mutex::new(BTreeMap::new()),
            parks,
            net,
        })
    }

    /// These cars on `net`, the network grown or with blocks dropped (spec
    /// 4.7.5 *Road traffic on a lean network*): every cell placed stays,
    /// so nothing is placed again and no car moves; only cells near a road
    /// that came (`changed`: [`RoadNetwork::changed_edges`]) are placed
    /// again, their cars standing until then, and those near one that went,
    /// far behind the riders, are forgotten.
    pub fn regrown(&self, net: Arc<RoadNetwork>, changed: &[usize]) -> Option<Self> {
        let next = Self::new(net)?;
        let (mut near, mut gone) = (HashSet::new(), HashSet::new());
        // A cell reads the roads within its slots' and cars' reach.
        const REACH_M: f64 = CELL_M * 0.25 + 60.0;
        for &e in changed {
            let points = [&next.net, &self.net]
                .into_iter()
                .filter_map(|n| n.graph().edges.get(e))
                .map(|x| &x.points)
                .find(|p| !p.is_empty());
            for w in points.map_or(&[][..], Vec::as_slice).windows(2) {
                let lo = cell_of([
                    w[0][0].min(w[1][0]) - REACH_M,
                    w[0][1].min(w[1][1]) - REACH_M,
                ]);
                let hi = cell_of([
                    w[0][0].max(w[1][0]) + REACH_M,
                    w[0][1].max(w[1][1]) + REACH_M,
                ]);
                let set = if next.net.edge(e).is_tombstone() {
                    &mut gone
                } else {
                    &mut near
                };
                for x in lo.0..=hi.0 {
                    set.extend((lo.1..=hi.1).map(|z| (x, z)));
                }
            }
        }
        if let (Ok(old), Ok(mut new)) = (self.cells.lock(), next.cells.lock()) {
            for (cell, p) in old.iter().filter(|(c, _)| !gone.contains(*c)) {
                new.insert(
                    *cell,
                    Placed {
                        stale: p.stale || near.contains(cell),
                        ..p.clone()
                    },
                );
            }
        }
        Some(next)
    }

    /// The cells placed now, and those of them to be placed again.
    pub fn cells_placed(&self) -> (usize, usize) {
        self.cells.lock().map_or((0, 0), |c| {
            (c.len(), c.values().filter(|p| p.stale).count())
        })
    }

    pub fn network(&self) -> &Arc<RoadNetwork> {
        &self.net
    }

    /// Tile `key` now.
    fn tile_state(&self, key: TileKey) -> TileState {
        (
            self.net.ground().is_some_and(|g| g.has_tile(key)),
            self.net.obstacles().map_or(0, |o| o.tile_version(key)),
        )
    }

    /// The cell's cars if it is placed and its tiles are as they were.
    fn placed(&self, cell: Cell) -> Option<Arc<[ParkedCar]>> {
        let m = self.cells.lock().ok()?;
        let p = m.get(&cell)?;
        (!p.stale && p.tiles.iter().all(|(k, t)| self.tile_state(*k) == *t)).then(|| p.cars.clone())
    }

    /// The cars of cell `cell`, placed when first asked and again when the
    /// ground or the solids under them changed.
    pub fn cell(&self, cell: (i32, i32)) -> Arc<[ParkedCar]> {
        if let Some(c) = self.placed(cell) {
            return c;
        }
        let mut p = self.begin(cell);
        self.go_on(&mut p, usize::MAX);
        self.finish(cell, p)
    }

    /// Places up to `spots` more spots of a cell that is not placed yet;
    /// the spots left to other cells. One placed at once takes some tens
    /// of milliseconds in a town, more than a frame or a server tick has.
    fn step(&self, cell: Cell, spots: usize) -> usize {
        let Ok(mut m) = self.placing.lock() else {
            return 0;
        };
        let mut p = m.remove(&cell).unwrap_or_else(|| self.begin(cell));
        let left = self.go_on(&mut p, spots);
        if p.next == p.slots.len() {
            self.finish(cell, p);
        } else {
            m.insert(cell, p);
        }
        left
    }

    fn begin(&self, cell: Cell) -> Placing {
        let (slots, tiles) = self.slots(cell);
        Placing {
            slots,
            next: 0,
            out: Vec::new(),
            strips: Strips::default(),
            tiles,
        }
    }

    /// Sets up to `spots` more cars down; how many it had left.
    fn go_on(&self, p: &mut Placing, spots: usize) -> usize {
        let end = p.slots.len().min(p.next.saturating_add(spots));
        for slot in &p.slots[p.next..end] {
            match self.stand(slot, &mut p.strips).1 {
                Ok((car, _)) => p.out.push((car, true)),
                Err(Refusal::NoGround) => p.out.push((slot.meant, false)),
                Err(_) => {}
            }
        }
        let left = spots - (end - p.next);
        p.next = end;
        left
    }

    /// The cell's cars without those that touch an earlier one (a corner
    /// where two streets' kerbs meet).
    fn finish(&self, cell: Cell, p: Placing) -> Arc<[ParkedCar]> {
        let mut kept: Vec<(ParkedCar, bool)> = Vec::with_capacity(p.out.len());
        for (c, grounded) in p.out {
            let clash = kept.iter().any(|(k, _)| {
                (k.pos[0] - c.pos[0]).hypot(k.pos[2] - c.pos[2]) < 6.0
                    && (c.corners().iter().any(|p| k.touches(*p, 0.1))
                        || k.corners().iter().any(|p| c.touches(*p, 0.1)))
            });
            if !clash {
                kept.push((c, grounded));
            }
        }
        let cars: Arc<[ParkedCar]> = kept.into_iter().filter(|k| k.1).map(|k| k.0).collect();
        if let Ok(mut m) = self.cells.lock() {
            m.insert(
                cell,
                Placed {
                    cars: cars.clone(),
                    tiles: p.tiles,
                    stale: false,
                },
            );
        }
        cars
    }

    /// Every spot of a cell and what became of it (for the measurements);
    /// those taken by a road or a solid left out.
    pub fn survey(&self, cell: Cell) -> Vec<Spot> {
        let mut strips = Strips::default();
        self.slots(cell)
            .0
            .iter()
            .filter_map(|slot| {
                let (taken, stands) = self.stand(slot, &mut strips);
                (!taken).then_some(Spot {
                    meant: slot.meant,
                    stands,
                })
            })
            .collect()
    }

    /// Sets the car of a slot down: where it was meant, else a little
    /// nearer to the road. Also whether its spot was taken.
    fn stand(&self, slot: &Slot, strips: &mut Strips) -> (bool, Result<(ParkedCar, f64), Refusal>) {
        let first = self.set_down(&slot.meant, slot.own, strips);
        let mut stands = first.map(|c| (c, 0.0));
        let mut by = 0.0;
        while !matches!(stands, Ok(_) | Err(Refusal::NoGround)) && by < slot.shift - 1e-6 {
            by = (by + SHIFT_STEP_M).min(slot.shift);
            let m = &slot.meant;
            let moved = ParkedCar {
                pos: [
                    m.pos[0] - slot.out[0] * by,
                    m.pos[1],
                    m.pos[2] - slot.out[1] * by,
                ],
                lateral: m.lateral - m.lateral.signum() * by,
                ..*m
            };
            if let Ok(c) = self.set_down(&moved, slot.own, strips) {
                stands = Ok((c, by));
            }
        }
        (first == Err(Refusal::Taken), stands)
    }

    /// The cells with cars within `radius` of `p`, the nearest first.
    fn cells_near(p: [f64; 2], radius: f64) -> Vec<Cell> {
        // Car parks reach a little out of their centre's cell.
        let r = radius + 100.0;
        let (a, b) = (cell_of([p[0] - r, p[1] - r]), cell_of([p[0] + r, p[1] + r]));
        let mut out: Vec<Cell> = (a.0..=b.0)
            .flat_map(|x| (a.1..=b.1).map(move |z| (x, z)))
            .collect();
        let d = |c: &Cell| {
            let m = |i: i32| (f64::from(i) + 0.5) * CELL_M;
            (m(c.0) - p[0]).hypot(m(c.1) - p[1])
        };
        out.sort_by(|a, b| d(a).total_cmp(&d(b)));
        out
    }

    /// [`Self::near`] for drawing, once a frame: at most `spots` spots are
    /// looked at in this call, the nearest cells first; the others' cars
    /// come with the next frames.
    pub fn near_drawn(&self, p: [f64; 2], radius: f64, spots: usize) -> Vec<ParkedCar> {
        let mut left = spots;
        let mut out: Vec<ParkedCar> = Vec::new();
        for cell in Self::cells_near(p, radius) {
            if left > 0 && self.placed(cell).is_none() {
                left = self.step(cell, left);
            }
            // Not placed on the tiles as they are now: what stood there
            // until it is.
            let Some(cars) = self
                .cells
                .lock()
                .ok()
                .and_then(|m| m.get(&cell).map(|p| p.cars.clone()))
            else {
                continue;
            };
            out.extend(
                cars.iter()
                    .filter(|c| (c.pos[0] - p[0]).hypot(c.pos[2] - p[1]) <= radius),
            );
        }
        out.sort_by_key(|c| c.id);
        out
    }

    /// The cars whose centre is within `radius` of `p` (x, z), by id.
    pub fn near(&self, p: [f64; 2], radius: f64) -> Vec<ParkedCar> {
        let mut out: Vec<ParkedCar> = Vec::new();
        for cell in Self::cells_near(p, radius) {
            out.extend(
                self.cell(cell)
                    .iter()
                    .filter(|c| (c.pos[0] - p[0]).hypot(c.pos[2] - p[1]) <= radius),
            );
        }
        out.sort_by_key(|c| c.id);
        out
    }

    /// Whether `cell` comes within `r` of `p`.
    fn reaches(cell: Cell, p: [f64; 2], r: f64) -> bool {
        let d = |i: i32, x: f64| {
            let lo = f64::from(i) * CELL_M;
            (lo - x).max(x - lo - CELL_M).max(0.0)
        };
        d(cell.0, p[0]).hypot(d(cell.1, p[1])) <= r
    }

    /// The cars as solids within the box (lo, hi) (12B: riders in wild mode).
    pub fn solids(&self, lo: [f64; 2], hi: [f64; 2], out: &mut Vec<Solid>) {
        let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
        let r = (hi[0] - lo[0]).hypot(hi[1] - lo[1]) / 2.0 + 3.0;
        let mut cars = Vec::new();
        for cell in Self::cells_near(mid, r) {
            if self.placed(cell).is_none() && !Self::reaches(cell, mid, r + READY_M) {
                self.step(cell, SOLID_SPOTS);
                continue;
            }
            cars.extend(
                self.cell(cell)
                    .iter()
                    .filter(|c| (c.pos[0] - mid[0]).hypot(c.pos[2] - mid[1]) <= r)
                    .copied(),
            );
        }
        cars.sort_by_key(|c: &ParkedCar| c.id);
        for c in cars {
            let s = c.solid();
            let (a, b) = s.bounds();
            if a[0] <= hi[0] && b[0] >= lo[0] && a[1] <= hi[1] && b[1] >= lo[1] {
                out.push(s);
            }
        }
    }

    /// Whether the box of `car` grown by 0.15 m touches a solid of the world.
    fn blocked(&self, car: &ParkedCar) -> bool {
        let Ok(mut w) = self.world.lock() else {
            return false;
        };
        if w.is_empty() {
            return false;
        }
        let r = car.half[0] + 0.5;
        let c = [car.pos[0], car.pos[2]];
        let mut solids = Vec::new();
        w.solids_near([c[0] - r, c[1] - r], [c[0] + r, c[1] + r], 0, &mut solids);
        solids.iter().any(|s| match s.shape {
            Shape::Circle { c, r } => car.touches(c, r + 0.15),
            Shape::Segment { a, b, half } => {
                let len = (b[0] - a[0]).hypot(b[1] - a[1]);
                let n = (len / 0.25).ceil().max(1.0) as usize;
                (0..=n).any(|k| {
                    let t = k as f64 / n as f64;
                    car.touches(
                        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
                        half + 0.15,
                    )
                })
            }
        })
    }

    /// Whether `car` reaches onto the carriageway of another road than
    /// `own` (a side street at a corner, a parallel road).
    fn on_other_road(&self, car: &ParkedCar, own: Option<usize>) -> bool {
        let net = &*self.net;
        let c = [car.pos[0], car.pos[2]];
        let pts = car.corners();
        net.edges_near(c, 20.0).into_iter().any(|e| {
            if Some(e) == own {
                return false;
            }
            let edge = net.edge(e);
            let half = edge.width_m / 2.0 + 0.3;
            let g = net.geometry(e);
            pts.iter().chain(std::iter::once(&c)).any(|p| {
                g.points.windows(2).any(|w| {
                    ocw_world::obstacles::segment_distance(
                        *p,
                        [w[0][0], w[0][2]],
                        [w[1][0], w[1][2]],
                    ) < half
                })
            })
        })
    }

    /// Sets `car` on the ground where it is, on edge `own` or in a car
    /// park: clear of the roads and the solids, and standing as a car would.
    fn set_down(
        &self,
        car: &ParkedCar,
        own: Option<usize>,
        strips: &mut Strips,
    ) -> Result<ParkedCar, Refusal> {
        if self.on_other_road(car, own) || self.blocked(car) {
            return Err(Refusal::Taken);
        }
        let c = [car.pos[0], car.pos[2]];
        let reach = car.half[0].hypot(car.half[1]) + stand::MARGIN_M * 1.5;
        let site = Site::new(&self.net, strips, c, reach, car.pos[1]);
        let wheels = Wheels::of(car.class, car.look);
        let (y, stand) = stand::settle(&site, c, car.heading, car.half, wheels)?;
        Ok(ParkedCar {
            pos: [c[0], y, c[1]],
            stand,
            ..*car
        })
    }

    /// The spots of a cell's cars (see the module), and the tiles they
    /// stand on.
    fn slots(&self, cell: Cell) -> (Vec<Slot>, Tiles) {
        let net = &*self.net;
        let Some(data) = net.road_rules().data else {
            return Default::default();
        };
        // The tiles as they are before the cars are set on them.
        let mut tiles: BTreeMap<TileKey, TileState> = BTreeMap::new();
        let mut see = |car: &ParkedCar| {
            if let Some(g) = net.ground() {
                // As far as a car moves and looks round itself.
                let r = car.half[0] + SHIFT_M + stand::ROWS_REACH_M;
                for (dx, dz) in [(-r, -r), (-r, r), (r, -r), (r, r)] {
                    let k = g.tile_of([car.pos[0] + dx, car.pos[2] + dz]);
                    tiles.entry(k).or_insert_with(|| self.tile_state(k));
                }
            }
        };
        let rules = net.road_rules();
        let mut out: Vec<Slot> = Vec::new();
        let centre = [
            (f64::from(cell.0) + 0.5) * CELL_M,
            (f64::from(cell.1) + 0.5) * CELL_M,
        ];
        // A car's id comes from its slot's hash: the same whichever other
        // cars stand, and however the graph numbers its edges.
        let id = |h: u64| 0x8000_0000u32 | (key(h, 15, 16, 17) as u32 & 0x7FFF_FFFF);
        let flip = if net.keep_left { -1.0 } else { 1.0 };
        // By the edges' own ids: a graph loaded in parts numbers them
        // otherwise, and of two cars that touch the first stays.
        let mut edges = net.edges_near(centre, CELL_M * 0.75);
        edges.sort_by_key(|&e| net.edge(e).id);
        for e in edges {
            let edge = net.edge(e);
            if edge.bridge || edge.tunnel {
                continue;
            }
            let base_occ = occupancy(edge.class);
            if base_occ <= 0.0 {
                continue;
            }
            let wr = rules.edge(edge);
            if !wr.has_traffic() {
                continue;
            }
            let core = super::world::edge_rule(&wr, edge.class);
            let total = core.lanes[0] + core.lanes[1];
            if total == 0 {
                continue;
            }
            let g = net.geometry(e);
            let len = g.length();
            let w = edge.width_m;
            // The lanes' centres, right of the centreline along the edge.
            let mut centres: Vec<f64> = Vec::new();
            for k in 0..core.lanes[0] {
                centres.push(flip * super::lateral_offset(&core, w, k));
            }
            for k in 0..core.lanes[1] {
                centres.push(-flip * super::lateral_offset(&core, w, k));
            }
            let stops: Vec<f64> = data.stops_of(edge).map(|s| f64::from(s.along_m)).collect();
            let controls: Vec<f64> = rules
                .controls_on(edge)
                .iter()
                .map(|c| f64::from(c.along_m))
                .collect();
            for side in [-1.0f64, 1.0] {
                let p = wr.parking[usize::from(side > 0.0)];
                let (occ, place) = if p.has_cars() {
                    (base_occ, p.place)
                } else if p.place == ParkingPlace::Unknown
                    && wr.urban
                    && matches!(edge.class, RoadClass::Residential | RoadClass::Unclassified)
                {
                    (base_occ * 0.5, ParkingPlace::Lane)
                } else {
                    continue;
                };
                let (slot, yaw, across) = match p.orientation {
                    ParkingOrientation::Parallel => (6.0, 0.0, VAN_HALF[1]),
                    ParkingOrientation::Diagonal => (
                        3.4,
                        std::f64::consts::FRAC_PI_4,
                        (VAN_HALF[0] + VAN_HALF[1]) * std::f64::consts::FRAC_1_SQRT_2,
                    ),
                    ParkingOrientation::Perpendicular => {
                        (2.6, std::f64::consts::FRAC_PI_2, VAN_HALF[0])
                    }
                };
                let lane_out = centres
                    .iter()
                    .map(|c| c * side)
                    .fold(f64::NEG_INFINITY, f64::max)
                    + LANE_HALF_W;
                let inner = (lane_out + LANE_CLEAR_M).max(RIDERS_CLEAR_M);
                let at_kerb = match place {
                    ParkingPlace::Lane => w / 2.0 - across - 0.15,
                    ParkingPlace::HalfOnKerb => w / 2.0,
                    _ => w / 2.0 + across + 0.2,
                };
                let lateral = at_kerb.max(inner + across);
                if lateral > w / 2.0 + across + 0.8 {
                    continue;
                }
                // As far towards the road as the lane allows.
                let tight = (lane_out + LANE_TIGHT_M).max(RIDERS_CLEAR_M) + across;
                let nearest = tight.max(lateral - SHIFT_M).min(lateral);
                let skey = key(self.seed, edge.id.0, u64::from(side > 0.0), 0x5107);
                let phase = unit_f(skey) * slot;
                let mut s = JUNCTION_GAP_M + phase + slot / 2.0;
                let mut k = 0u64;
                while s < len - JUNCTION_GAP_M {
                    let here = s;
                    s += slot;
                    k += 1;
                    let h = key(skey, k, 1, 2);
                    if unit_f(h) >= occ {
                        continue;
                    }
                    if stops.iter().any(|&x| (x - here).abs() < STOP_GAP_M)
                        || controls.iter().any(|&x| (x - here).abs() < 10.0)
                    {
                        continue;
                    }
                    let at = (here + (unit_f(key(h, 3, 4, 5)) - 0.5) * 0.4).clamp(0.0, len);
                    // Not beside a wall: the road is narrower there.
                    let span = net.edge_span(e, at);
                    if [span.left, span.right][usize::from(side > 0.0)] < w / 2.0 - 0.01 {
                        continue;
                    }
                    let pt = g.point_at(at);
                    let (a, b) = (
                        g.point_at((at - 1.0).max(0.0)),
                        g.point_at((at + 1.0).min(len)),
                    );
                    let dir = ocw_world::network::unit([b[0] - a[0], b[2] - a[2]]);
                    let right = [-dir[1], dir[0]];
                    let c = [
                        pt[0] + right[0] * lateral * side,
                        pt[2] + right[1] * lateral * side,
                    ];
                    // Parallel cars face the way of their side's traffic.
                    let forward = if core.lanes[1] == 0 || core.lanes[0] == 0 {
                        core.lanes[0] > 0
                    } else {
                        (side > 0.0) != net.keep_left
                    };
                    let mut hd = if forward { dir } else { [-dir[0], -dir[1]] };
                    if yaw != 0.0 {
                        // Nose towards the kerb (perpendicular: either way).
                        let turn = if yaw > 1.0 && unit_f(key(h, 6, 7, 8)) < 0.5 {
                            -yaw
                        } else {
                            yaw
                        } * if forward { side } else { -side };
                        let (sn, cs) = turn.sin_cos();
                        hd = [hd[0] * cs - hd[1] * sn, hd[0] * sn + hd[1] * cs];
                    }
                    let van = unit_f(key(h, 9, 10, 11)) < 0.08;
                    let half = if van { VAN_HALF } else { CAR_HALF };
                    if cell_of(c) != cell {
                        continue;
                    }
                    let meant = ParkedCar {
                        id: id(h),
                        class: if van {
                            VehicleClass::Van
                        } else {
                            VehicleClass::Car
                        },
                        look: key(h, 12, 13, 14) as u32,
                        pos: [c[0], pt[1], c[1]],
                        stand: Stand::default(),
                        heading: hd,
                        half,
                        edge: Some(e as u32),
                        lateral: lateral * side,
                    };
                    see(&meant);
                    out.push(Slot {
                        meant,
                        own: Some(e),
                        out: [right[0] * side, right[1] * side],
                        shift: lateral - nearest,
                    });
                }
            }
        }
        // Surface car parks with their centre in this cell.
        for p in self.parks.get(&cell).map_or(&[][..], Vec::as_slice) {
            let c0 = [f64::from(p.pos[0]), f64::from(p.pos[1])];
            let dir = p
                .edge
                .and_then(|id| net.edge_index(id))
                .map_or([1.0, 0.0], |e| {
                    let g = net.geometry(e);
                    let len = g.length();
                    let at = f64::from(p.along_m).clamp(0.0, len);
                    let (a, b) = (
                        g.point_at((at - 2.0).max(0.0)),
                        g.point_at((at + 2.0).min(len)),
                    );
                    ocw_world::network::unit([b[0] - a[0], b[2] - a[2]])
                });
            let right = [-dir[1], dir[0]];
            let cap = usize::from(p.capacity.min(400));
            // Double rows of perpendicular spaces 2.5 × 5 m, 6 m aisles.
            let side_m = (cap as f64 * 25.0).sqrt();
            let rows = ((side_m / 8.0).round() as usize).max(1);
            let per_row = cap.div_ceil(rows);
            let road_y = net.nearest_within(c0, 80.0).map_or(0.0, |(_, _, _, y)| y);
            let ground = net.ground();
            let pkey = key(self.seed, p.osm_id as u64, 0xCA2, 0);
            for r in 0..rows {
                let across = (r as f64 - (rows as f64 - 1.0) / 2.0) * 8.0;
                for k in 0..per_row {
                    let along = (k as f64 - (per_row as f64 - 1.0) / 2.0) * 2.5;
                    let h = key(pkey, r as u64, k as u64, 1);
                    if unit_f(h) >= 0.55 {
                        continue;
                    }
                    let c = [
                        c0[0] + dir[0] * along + right[0] * across,
                        c0[1] + dir[1] * along + right[1] * across,
                    ];
                    // Nose to the row's middle line (rows alternate).
                    let s = if r % 2 == 0 { 1.0 } else { -1.0 };
                    let van = unit_f(key(h, 9, 10, 11)) < 0.06;
                    let meant = ParkedCar {
                        id: id(h),
                        class: if van {
                            VehicleClass::Van
                        } else {
                            VehicleClass::Car
                        },
                        look: key(h, 12, 13, 14) as u32,
                        pos: [
                            c[0],
                            ground.and_then(|g| g.height(c[0], c[1])).unwrap_or(road_y),
                            c[1],
                        ],
                        stand: Stand::default(),
                        heading: [right[0] * s, right[1] * s],
                        half: if van { VAN_HALF } else { CAR_HALF },
                        edge: None,
                        lateral: 0.0,
                    };
                    see(&meant);
                    out.push(Slot {
                        meant,
                        own: None,
                        out: [0.0; 2],
                        shift: 0.0,
                    });
                }
            }
        }
        (out, tiles.into_iter().collect())
    }
}
