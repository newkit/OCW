//! The ride frame at a UTM zone seam (spec 4.7.5 W1, stage E3).
//!
//! A ride's metres are one zone's: the zone the ride started in, its
//! neighbour zone's tiles and roads mapped in by a rigid [`Frame`]
//! (rotation by the two grids' convergences plus a shift, fitted where the
//! roads cross, spec 4.7.4 S-3a). Deep in the neighbour zone that frame
//! drifts (1.4 m at 16 km along the border) and the start zone's
//! projection, used for latitude / longitude, runs 0.1 – 0.5 % off. So the
//! ride frame **rebases** when the rider is more than
//! [`REBASE_PAST_SEAM_M`] past the seam: everything that holds positions
//! is moved by one rigid rotation plus shift into the new zone's own
//! metres ([`crate::WorldSet::rebase`]); the picture does not change.
//!
//! - [`ZoneFrames`]: where the set's metres lie on the globe – each point
//!   turned into latitude / longitude by the zone member it lies in (not by
//!   the home projection alone, which is up to about 100 m off 100 km into
//!   the next zone), and the angle between the frame's grid north and true
//!   north there (the sun's and the wind's bearings).
//! - [`RideFrame`]: the 2 km rule – which member's metres the ride should
//!   be in for a rider at a point, with the seam's band as the hysteresis.
//! - [`map_route`] / [`crate::RidePath::mapped`]: the 3D caches of the
//!   ridden lines moved by the rebase's frame (their lengths kept).
//!
//! Pure: no files, threads or clocks (spec 3.5).

use crate::geo::{Projection, UtmZone};
use crate::route::Route;
use crate::world_set::{Frame, WorldSet};

/// The ride frame rebases when the rider is this far past a zone seam
/// (m, along the parallel; spec 4.7.5 W1): out of the 2 km band built in
/// both zones ([`crate::grid::OVERLAP_M`]).
pub const REBASE_PAST_SEAM_M: f64 = 2000.0;

/// One member of a ride's world: its projection and its map into the
/// set's metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoneMember {
    pub projection: Projection,
    /// The member's metres → the set's metres.
    pub frame: Frame,
}

impl ZoneMember {
    fn zone(&self) -> Option<UtmZone> {
        match self.projection {
            Projection::Utm(f) => Some(f.zone),
            Projection::Local(_) => None,
        }
    }

    fn geo(&self, p: [f64; 2]) -> (f64, f64) {
        self.projection.unproject(self.frame.invert(p))
    }

    fn project(&self, lat: f64, lon: f64) -> [f64; 2] {
        self.frame.apply(self.projection.project(lat, lon))
    }
}

/// Where the set's metres lie on the globe (see the module docs): each
/// member with its projection and frame, the set's own projection first.
#[derive(Debug, Clone, PartialEq)]
pub struct ZoneFrames {
    /// The member whose metres the set's are (frame: identity) first.
    members: Vec<ZoneMember>,
    /// Their places in the world set (`members[i]` is the set's member
    /// `index[i]`).
    index: Vec<usize>,
}

impl ZoneFrames {
    /// The frames of a world set (its frame member first).
    pub fn of(set: &WorldSet) -> Self {
        let first = set.frame_member();
        let mut order: Vec<usize> = vec![first];
        order.extend((0..set.len()).filter(|&i| i != first));
        Self {
            members: order
                .iter()
                .map(|&i| {
                    let m = &set.members()[i];
                    ZoneMember {
                        projection: m.projection,
                        frame: m.frame,
                    }
                })
                .collect(),
            index: order,
        }
    }

    /// One projection, no seams (a single package or route).
    pub fn single(projection: Projection) -> Self {
        Self {
            members: vec![ZoneMember {
                projection,
                frame: Frame::IDENTITY,
            }],
            index: vec![0],
        }
    }

    /// The projection of the set's metres.
    pub fn projection(&self) -> Projection {
        self.members[0].projection
    }

    /// Whether the members lie in more than one UTM zone (a world across
    /// a zone seam).
    pub fn crosses_zones(&self) -> bool {
        let first = self.members[0].zone();
        first.is_some()
            && self
                .members
                .iter()
                .any(|m| m.zone().is_some_and(|z| Some(z) != first))
    }

    /// The member that turns `p` (set metres) into latitude / longitude:
    /// the one of the zone `p` lies in (its own guess of the point is in
    /// its zone), else the set's own. Within the 2 km band both zones are
    /// right to centimetres; the zone's own is taken.
    fn member_at(&self, p: [f64; 2]) -> &ZoneMember {
        if self.members.len() > 1 {
            for m in &self.members {
                let Some(z) = m.zone() else { continue };
                let (lat, lon) = m.geo(p);
                if UtmZone::of(lat, lon) == z {
                    return m;
                }
            }
        }
        &self.members[0]
    }

    /// (lat, lon) of `p` (set metres), by the zone it lies in.
    pub fn geo(&self, p: [f64; 2]) -> (f64, f64) {
        self.member_at(p).geo(p)
    }

    /// The set's metres of (lat, lon), by the zone it lies in.
    pub fn project(&self, lat: f64, lon: f64) -> [f64; 2] {
        if self.members.len() > 1 {
            let z = UtmZone::of(lat, lon);
            if let Some(m) = self.members.iter().find(|m| m.zone() == Some(z)) {
                return m.project(lat, lon);
            }
        }
        self.members[0].project(lat, lon)
    }

    /// The bearing of true north at `p` in the set's grid (degrees,
    /// clockwise from the grid's north, −z): a true bearing `b` (the sun's
    /// azimuth, where the wind comes from) is at `b + true_north_deg(p)` in
    /// the set's metres. The zone's grid convergence where the set is in a
    /// zone's own metres, plus the frame's rotation where a neighbour zone
    /// is mapped in – so a bearing keeps its direction on the ground when
    /// the frame rebases.
    pub fn true_north_deg(&self, p: [f64; 2]) -> f64 {
        let m = self.member_at(p);
        let (lat, lon) = m.geo(p);
        // A step of about 10 m north along the meridian.
        let q = m.project(lat + 1e-4, lon);
        let a = m.project(lat, lon);
        let (dx, dz) = (q[0] - a[0], q[1] - a[1]);
        dx.atan2(-dz).to_degrees()
    }

    /// The set member (its place in the [`WorldSet`]) of the zone the
    /// rider at `p` is more than [`REBASE_PAST_SEAM_M`] inside, when that
    /// is not the zone of the set's metres: where the ride frame rebases
    /// to. `None`: stay (the set's own zone, the 2 km band, a zone without
    /// a member, or no zones at all).
    pub fn rebase_target(&self, p: [f64; 2]) -> Option<usize> {
        let own = self.members[0].zone()?;
        let (lat, lon) = self.geo(p);
        let z = UtmZone::of(lat, lon);
        if z == own || crate::grid::zone_border_distance_m(z, lat, lon) <= REBASE_PAST_SEAM_M {
            return None;
        }
        let i = self.members.iter().position(|m| m.zone() == Some(z))?;
        Some(self.index[i])
    }
}

/// The ride frame (spec 4.7.5 W1): the map from the session's metres –
/// the server's and the wire's, the zone the ride started in – into the
/// metres the app draws in, which follow the rider across zone seams.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RideFrame {
    /// The session's metres → the drawn metres.
    pub from_session: Frame,
    /// The world-set member whose metres are drawn (0: the session's).
    pub member: usize,
    /// How many times the frame has rebased (renderers re-place on it).
    pub rebases: u32,
}

impl Default for RideFrame {
    fn default() -> Self {
        Self {
            from_session: Frame::IDENTITY,
            member: 0,
            rebases: 0,
        }
    }
}

impl RideFrame {
    /// Whether the drawn metres are the session's.
    pub fn is_session(&self) -> bool {
        self.from_session.is_identity()
    }

    /// A point of the session's metres in the drawn ones.
    pub fn to_view(&self, p: [f64; 2]) -> [f64; 2] {
        self.from_session.apply(p)
    }

    /// A point (x, y, z) of the session's metres in the drawn ones.
    pub fn to_view3(&self, p: [f64; 3]) -> [f64; 3] {
        self.from_session.apply3(p)
    }

    /// A point of the drawn metres in the session's.
    pub fn to_session(&self, p: [f64; 2]) -> [f64; 2] {
        self.from_session.invert(p)
    }

    /// Checks the rider at `p` (drawn metres) against the seam rule and
    /// rebases `set` (the drawn world, in this frame's metres) when due:
    /// returns the map from the old drawn metres to the new ones (for the
    /// camera and everything else drawn), `None` when nothing changes.
    pub fn follow(&mut self, set: &mut WorldSet, p: [f64; 2]) -> Option<Frame> {
        let to = ZoneFrames::of(set).rebase_target(p)?;
        let f = set.rebase(to)?;
        self.from_session = self.from_session.then(&f);
        self.member = to;
        self.rebases += 1;
        Some(f)
    }
}

/// A route's points moved by `frame` (rigid: lengths, grades and
/// distances kept; the directions turned), placed on the globe by
/// `projection` (the new metres').
pub fn map_route(route: &Route, frame: &Frame, projection: Option<Projection>) -> Route {
    route.mapped(frame, projection)
}

pub mod made_up;
#[cfg(test)]
mod tests;
