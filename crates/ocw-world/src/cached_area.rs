//! The area of the world on the device while the network is down (spec
//! 4.7.4 *When the network drops mid-ride*): a streamed world rides on in
//! the tiles it has cached and never beyond – the road network offers no
//! exit whose edge leaves them, and a route turns where its next step
//! would ([`crate::TurnReason::Uncached`]). Set on the network by the app
//! when its stream goes offline and cleared when it is back; shared by
//! every clone of the network (the local server's riders and the
//! client's paths), like the closure gates.

use std::collections::BTreeSet;
use std::sync::{Arc, RwLock};

/// The tiles on the device (tile keys in the package's metres).
#[derive(Debug, Clone, PartialEq)]
pub struct CachedArea {
    pub tile_size_m: f64,
    pub tiles: BTreeSet<(i32, i32)>,
}

impl CachedArea {
    pub fn new(tile_size_m: f64, tiles: impl IntoIterator<Item = (i32, i32)>) -> Self {
        Self {
            tile_size_m,
            tiles: tiles.into_iter().collect(),
        }
    }

    fn key(&self, p: [f64; 2]) -> (i32, i32) {
        (
            (p[0] / self.tile_size_m).floor() as i32,
            (p[1] / self.tile_size_m).floor() as i32,
        )
    }

    /// Whether the tile under `p` is on the device.
    pub fn has_point(&self, p: [f64; 2]) -> bool {
        self.tiles.contains(&self.key(p))
    }

    /// Whether a whole polyline lies on tiles on the device (checked every
    /// quarter tile along it).
    pub fn has_polyline(&self, points: &[[f64; 2]]) -> bool {
        let step = (self.tile_size_m / 4.0).max(1.0);
        if let [p] = points {
            return self.has_point(*p);
        }
        points.windows(2).all(|w| {
            let (a, b) = (w[0], w[1]);
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            let n = (len / step).ceil().max(1.0) as usize;
            (0..=n).all(|i| {
                let t = i as f64 / n as f64;
                self.has_point([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t])
            })
        })
    }
}

/// The network's cached area (`None`: online, every road rides), shared
/// by every clone of the network.
#[derive(Debug, Clone, Default)]
pub struct CachedAreaHandle(Arc<RwLock<Option<Arc<CachedArea>>>>);

impl CachedAreaHandle {
    pub fn get(&self) -> Option<Arc<CachedArea>> {
        match self.0.read() {
            Ok(g) => g.clone(),
            Err(p) => p.into_inner().clone(),
        }
    }

    /// Puts `area` in force (`None`: online again); whether it changed.
    pub fn set(&self, area: Option<CachedArea>) -> bool {
        let mut w = match self.0.write() {
            Ok(w) => w,
            Err(p) => p.into_inner(),
        };
        if w.as_deref() == area.as_ref() {
            return false;
        }
        *w = area.map(Arc::new);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_polyline_is_cached_only_when_every_tile_under_it_is() {
        let a = CachedArea::new(1000.0, [(0, 0), (1, 0)]);
        assert!(a.has_point([1500.0, 10.0]));
        assert!(!a.has_point([2500.0, 10.0]));
        assert!(a.has_polyline(&[[100.0, 500.0], [1900.0, 500.0]]));
        // Its ends are cached, its middle dips into row -1.
        assert!(!a.has_polyline(&[[100.0, 500.0], [900.0, -300.0], [1900.0, 500.0]]));
        assert!(!a.has_polyline(&[[100.0, 500.0], [2100.0, 500.0]]));
        let h = CachedAreaHandle::default();
        let clone = h.clone();
        assert!(h.set(Some(a.clone())));
        assert!(!h.set(Some(a)));
        assert!(clone.get().is_some());
        assert!(h.set(None));
        assert!(clone.get().is_none());
    }
}
