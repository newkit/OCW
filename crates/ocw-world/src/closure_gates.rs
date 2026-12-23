//! The gaps of the "Road closed" barriers (spec 14 Phase 18, 18D / 18L;
//! decided 2026-11-30: "the road closed barrier should be placed on the
//! road, but such that you can ride around if you want"): a barrier stands
//! on the carriageway at the entry end of a live closure and leaves a gap
//! in the middle of the road; autodrive, every bot and the client's
//! prediction steer their riding line through it
//! ([`crate::riding_line::riding_line`]).
//!
//! The gates live in the [`crate::RoadNetwork`] as a shared, replaceable
//! set ([`GateHandle`]): the server sets them from the live road events it
//! lays over its traffic, the client from the events it was sent – both
//! with `ocw_sim::traffic::live::closure_gates`, so they agree (spec 6.1).
//! A rider steering by hand gets no help and may ride into a board: riders
//! on the road do not collide with the world (spec 14 Phase 12 K3, Q7).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

/// A rider's line through a gap keeps this far from either side of it
/// (m, between the line and the board's end): half a rider's width
/// (0.25 m, `ocw_sim::collide::BODY_WIDTH_M`) and as much again.
pub const GAP_CLEAR_M: f64 = 0.5;
/// The line is on the gap's line from this far before the barrier (m;
/// autodrive follows its line about 1.5 s behind – 15 m at 10 m/s – so the
/// rider is in the gap well before the boards) …
pub const HOLD_BEFORE_M: f64 = 35.0;
/// … to this far after it (m) …
pub const HOLD_AFTER_M: f64 = 3.0;
/// … and eases into it over this far before (m; a rider turns by at most
/// 0.2 rad under autodrive, so this is room for 5 m across). A barrier just
/// past a junction comes into the path at the junction's lock point –
/// 20 m before it at walking pace, 41 m at 10 m/s, 72 m at 15 m/s – and
/// the line then moves at once by what applies there.
pub const EASE_IN_M: f64 = 45.0;
/// … and back to the usual line over this far after (m).
pub const EASE_OUT_M: f64 = 20.0;

/// One barrier's gap on a graph edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gate {
    /// The edge it stands on.
    pub edge: usize,
    /// Where along it (m from the edge's `from` vertex).
    pub along_m: f64,
    /// The free gap across the road, (from, to) m right of the centreline
    /// looking along the edge's forward direction (`from < to`).
    pub gap_fwd: (f64, f64),
    /// The boards (ends in local x, z): solid for a rider who leaves the
    /// road's line (wild mode, spec 14 Phase 12 K3).
    pub boards: [Option<([f64; 2], [f64; 2])>; 2],
}

/// A gate as a path sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathGate {
    /// The path distance of the barrier.
    pub at: f64,
    /// The gap, (from, to) m right of the centreline in the direction of
    /// travel (`from < to`).
    pub gap: (f64, f64),
}

impl PathGate {
    /// `line` moved into the gap: held [`GAP_CLEAR_M`] inside its ends (a
    /// gap narrower than twice that: its middle).
    pub fn line_in_gap(&self, line: f64) -> f64 {
        let (lo, hi) = (self.gap.0 + GAP_CLEAR_M, self.gap.1 - GAP_CLEAR_M);
        if lo > hi {
            (self.gap.0 + self.gap.1) / 2.0
        } else {
            line.clamp(lo, hi)
        }
    }

    /// How much of the gap's line applies at path distance `d` (0 … 1):
    /// all of it from [`HOLD_BEFORE_M`] before the barrier to
    /// [`HOLD_AFTER_M`] after, eased (smoothstep) over [`EASE_IN_M`]
    /// before and [`EASE_OUT_M`] after.
    pub fn weight(&self, d: f64) -> f64 {
        let x = if d < self.at - HOLD_BEFORE_M {
            1.0 - (self.at - HOLD_BEFORE_M - d) / EASE_IN_M
        } else if d > self.at + HOLD_AFTER_M {
            1.0 - (d - self.at - HOLD_AFTER_M) / EASE_OUT_M
        } else {
            1.0
        };
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    }

    /// The riding line `line` at path distance `d` with this gate.
    pub fn apply(&self, d: f64, line: f64) -> f64 {
        let k = self.weight(d);
        line + (self.line_in_gap(line) - line) * k
    }
}

/// The gates of a network, by edge.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Gates {
    by_edge: BTreeMap<usize, Vec<Gate>>,
}

impl Gates {
    pub fn new(list: impl IntoIterator<Item = Gate>) -> Self {
        let mut by_edge: BTreeMap<usize, Vec<Gate>> = BTreeMap::new();
        for g in list {
            by_edge.entry(g.edge).or_default().push(g);
        }
        for v in by_edge.values_mut() {
            v.sort_by(|a, b| a.along_m.total_cmp(&b.along_m));
        }
        Self { by_edge }
    }

    pub fn is_empty(&self) -> bool {
        self.by_edge.is_empty()
    }

    pub fn len(&self) -> usize {
        self.by_edge.values().map(Vec::len).sum()
    }

    /// The gates on edge `e`, by distance along it.
    pub fn on_edge(&self, e: usize) -> &[Gate] {
        self.by_edge.get(&e).map_or(&[], Vec::as_slice)
    }

    /// Every gate.
    pub fn iter(&self) -> impl Iterator<Item = &Gate> + '_ {
        self.by_edge.values().flatten()
    }
}

/// The network's gates, shared by every clone of the network and replaced
/// as a whole when the live events change.
#[derive(Debug, Clone, Default)]
pub struct GateHandle(Arc<Shared>);

#[derive(Debug, Default)]
struct Shared {
    gates: RwLock<Arc<Gates>>,
    /// Whether there are any: asked for every rider on every tick, without
    /// the lock.
    any: AtomicBool,
}

impl GateHandle {
    /// The gates now.
    pub fn get(&self) -> Arc<Gates> {
        match self.0.gates.read() {
            Ok(g) => g.clone(),
            Err(p) => p.into_inner().clone(),
        }
    }

    /// Whether there are any gates now.
    pub fn any(&self) -> bool {
        self.0.any.load(Ordering::Acquire)
    }

    /// Puts `gates` in force; whether they changed.
    pub fn set(&self, gates: Gates) -> bool {
        let mut w = match self.0.gates.write() {
            Ok(w) => w,
            Err(p) => p.into_inner(),
        };
        if **w == gates {
            return false;
        }
        let any = !gates.is_empty();
        *w = Arc::new(gates);
        self.0.any.store(any, Ordering::Release);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate() -> PathGate {
        PathGate {
            at: 100.0,
            gap: (-0.8, 0.8),
        }
    }

    #[test]
    fn the_line_moves_into_the_gap_and_back() {
        let g = gate();
        // Far before and after: the usual line.
        assert_eq!(g.apply(20.0, 1.75), 1.75);
        assert_eq!(g.apply(130.0, 1.75), 1.75);
        // At the barrier and before it: inside the gap, clear of the
        // boards.
        for d in [65.0, 80.0, 97.0, 100.0, 103.0] {
            let l = g.apply(d, 1.75);
            assert!((l - 0.3).abs() < 1e-12, "{d}: {l}");
        }
        // A line already in the gap stays.
        assert_eq!(g.apply(100.0, 0.1), 0.1);
        // Easing: monotone on the way in.
        let mut last = 1.75;
        for i in 0..=50 {
            let l = g.apply(15.0 + f64::from(i), 1.75);
            assert!(l <= last + 1e-12);
            last = l;
        }
        // A gap narrower than two clearances: its middle.
        let narrow = PathGate {
            at: 0.0,
            gap: (0.0, 0.6),
        };
        assert_eq!(narrow.line_in_gap(2.0), 0.3);
    }

    #[test]
    fn the_handle_is_shared_and_says_when_it_changed() {
        let h = GateHandle::default();
        let other = h.clone();
        assert!(h.get().is_empty());
        let g = Gates::new([
            Gate {
                edge: 3,
                along_m: 20.0,
                gap_fwd: (-0.8, 0.8),
                boards: [None, None],
            },
            Gate {
                edge: 3,
                along_m: 6.0,
                gap_fwd: (-0.8, 0.8),
                boards: [None, None],
            },
        ]);
        assert!(h.set(g.clone()));
        assert!(!other.set(g));
        assert_eq!(other.get().len(), 2);
        assert_eq!(other.get().on_edge(3)[0].along_m, 6.0);
        assert!(other.get().on_edge(4).is_empty());
        assert!(h.set(Gates::default()));
        assert!(other.get().is_empty());
    }
}
