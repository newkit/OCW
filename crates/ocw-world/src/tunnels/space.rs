//! The space inside the tunnels (spec 4.6.1 *Rule: no plant on a road*, *In
//! a tunnel*, 2026-12-24): the tubes, boxes and galleries of a tunnel's way
//! as volumes – floor, walls, roof, lining – and the cut in front of its
//! portals, open to the sky. One test for everything that is placed or
//! drawn ([`Volume::hit`]): the world builder, both apps and the server's
//! trunks ask it through [`crate::road_clear::RoadSpace`].

use super::mouth::{Mouth, roofed};
use super::{
    BOX_ROOF_M, CROWN_M, FRAME_M, GALLERY_ROOF_M, LINING_M, Section, SectionKind, WALL_M,
    half_width, point_dir, roof_height,
};
use crate::graph::{Edge, PROFILE_STEP_M, RoadClass};
use crate::road_clear::{Part, PlantShape};

/// A trunk keeps its foot this far over the lining (m): its roots.
pub const ROOT_M: f64 = 0.5;
/// The ground on a tunnel's floor (a gallery's) lies up to this far under
/// the road (m).
const FLOOR_UNDER_M: f64 = 1.0;
/// The slices a plant is tested in (m of height).
const SLICE_M: f64 = 0.25;

/// What is over the road.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Roof {
    /// The bored tube's arch.
    Arch,
    /// A flat roof this high (a box, a gallery; m).
    Flat(f64),
    /// None: the cut in front of a portal, open to the sky.
    Sky,
}

/// A straight piece of a tunnel's inside.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Volume {
    pub a: [f64; 2],
    pub b: [f64; 2],
    /// The road's height at `a` and `b`.
    pub ya: f64,
    pub yb: f64,
    /// From the road's centre to the inner wall (m).
    pub half: f64,
    pub roof: Roof,
    pub class: RoadClass,
    /// The graph edge.
    pub edge: u32,
}

/// How a thing reaches into a tunnel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub part: Part,
    /// The nearest point of the road's centre line.
    pub at: [f64; 2],
    /// By how much it reaches in (m).
    pub by_m: f64,
    /// The foot's distance from the wall (negative: between the walls).
    pub edge_m: f64,
    /// In the cut in front of a portal, not under the roof.
    pub outside: bool,
    /// The foot itself is in the tube: over its floor, between its walls,
    /// under its roof (not only the roots, the trunk or the crown reach in).
    pub foot_inside: bool,
}

impl Volume {
    /// The nearest point of the axis to `p`: distance, point, road height.
    pub fn nearest(&self, p: [f64; 2]) -> (f64, [f64; 2], f64) {
        let (dx, dz) = (self.b[0] - self.a[0], self.b[1] - self.a[1]);
        let l2 = dx * dx + dz * dz;
        let t = if l2 > 0.0 {
            (((p[0] - self.a[0]) * dx + (p[1] - self.a[1]) * dz) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let c = [self.a[0] + dx * t, self.a[1] + dz * t];
        (
            crate::junction::len(p[0] - c[0], p[1] - c[1]),
            c,
            self.ya + (self.yb - self.ya) * t,
        )
    }

    /// The inner roof's height over the road `l` metres beside its centre
    /// (`None`: no roof there).
    fn roof_at(&self, l: f64) -> Option<f64> {
        match self.roof {
            Roof::Arch => Some(roof_height(l, self.half)),
            Roof::Flat(h) => Some(h),
            Roof::Sky => None,
        }
    }

    /// Half the clear width `h` metres over the road (`None`: over the
    /// roof).
    fn half_at(&self, h: f64) -> Option<f64> {
        match self.roof {
            Roof::Arch if h >= CROWN_M => None,
            Roof::Arch if h > WALL_M => {
                let t = (h - WALL_M) / (CROWN_M - WALL_M);
                Some(self.half * (1.0 - t * t).max(0.0).sqrt())
            }
            Roof::Flat(r) if h >= r => None,
            _ => Some(self.half),
        }
    }

    /// Whether `p` (x, y, z) lies inside, under the roof (`false` in a cut
    /// open to the sky).
    pub fn contains(&self, p: [f64; 3]) -> bool {
        let (d, _, y) = self.nearest([p[0], p[2]]);
        d <= self.half + 0.05
            && self
                .roof_at(d.min(self.half))
                .is_some_and(|r| (-0.05..=r + 0.05).contains(&(p[1] - y)))
    }

    /// The height of the tunnel's outside (the lining's top) over (x, z)
    /// `p`; `None`: `p` is not over a roofed tunnel.
    pub fn top(&self, p: [f64; 2]) -> Option<f64> {
        let (d, _, y) = self.nearest(p);
        if d > self.half + LINING_M {
            return None;
        }
        Some(y + self.roof_at(d.min(self.half))? + LINING_M)
    }

    /// Whether (and how) a thing of `shape` standing at `foot` (x, y, z)
    /// reaches into the clear profile. What stands clearly over the lining
    /// – the forest on the hill – does not.
    pub fn hit(&self, foot: [f64; 3], shape: &PlantShape) -> Option<Hit> {
        let p = [foot[0], foot[2]];
        let (d, at, road_y) = self.nearest(p);
        let widest = shape.crown_m.max(shape.trunk_m);
        if d >= self.half + LINING_M + widest {
            return None;
        }
        let over = foot[1] - road_y; // the foot over the road
        if over + shape.height_m <= 0.0 {
            return None; // under the floor
        }
        let of = |part, by_m: f64| Hit {
            part,
            at,
            by_m,
            edge_m: d - self.half,
            outside: self.roof == Roof::Sky,
            foot_inside: d < self.half
                && over > -FLOOR_UNDER_M
                && self.roof_at(d).is_some_and(|r| over < r),
        };
        let stem = if shape.trunk_m > 0.0 {
            Part::Trunk
        } else {
            Part::Surface
        };
        let Some(roof) = self.roof_at(d.min(self.half)) else {
            // The cut has no ground at any height: only the foot counts,
            // the crowns over the road are the road rule's matter.
            let by = self.half + shape.trunk_m - d;
            return (by > 0.0).then(|| of(stem, by));
        };
        let roots = if shape.trunk_m > 0.0 { ROOT_M } else { 0.0 };
        if d < self.half + LINING_M && over >= 0.0 {
            // The foot in the tube, its lining or right on it.
            let by = roof + LINING_M + roots - over;
            if by > 0.0 {
                return Some(of(stem, by));
            }
            if over >= CROWN_M + LINING_M {
                return None;
            }
        }
        // Slice by slice: the plant's radius against the clear width.
        let mut worst: Option<Hit> = None;
        let mut h = over.max(0.0);
        let top = over + shape.height_m;
        while h < top {
            let Some(clear) = self.half_at(h) else { break };
            let to = (h + SLICE_M).min(top);
            let crown = shape.crown_within(h - over, to - over);
            let r = crown.max(shape.trunk_m);
            let by = clear + r - d;
            if by > 0.0 && worst.is_none_or(|w| by > w.by_m) {
                let part = if d - shape.trunk_m < clear {
                    stem
                } else {
                    Part::Crown
                };
                worst = Some(of(part, by));
            }
            h += SLICE_M;
        }
        worst
    }
}

/// The volumes of tunnel edge `e` (number `index` of the graph): its
/// roofed stretches out to their portals' frames, its galleries, and the
/// cut in front of each mouth ([`Mouth::approach_m`]). Without stored
/// `sections` the whole edge counts as a tube.
pub fn volumes(
    e: &Edge,
    index: u32,
    sections: Option<&[Section]>,
    mouths: &[Mouth],
) -> Vec<Volume> {
    let e = &*super::unhooked(e);
    let len = e.length_m();
    let whole = [Section {
        from: 0.0,
        to: len,
        kind: SectionKind::Bored,
    }];
    let half = half_width(e.width_m);
    let mut out = Vec::new();
    for k in sections.unwrap_or(&whole) {
        let roof = match k.kind {
            SectionKind::Bored => Roof::Arch,
            SectionKind::Box => Roof::Flat(BOX_ROOF_M),
            SectionKind::Gallery { .. } => Roof::Flat(GALLERY_ROOF_M),
            SectionKind::Open => continue,
        };
        let (mut from, mut to) = (k.from.clamp(0.0, len), k.to.clamp(0.0, len));
        if roofed(k.kind) {
            for m in mouths.iter().filter(|m| m.kind == k.kind) {
                if m.out < 0.0 && (m.s - k.from).abs() < 3.0 {
                    from = (m.s - FRAME_M).max(0.0);
                }
                if m.out > 0.0 && (m.s - k.to).abs() < 3.0 {
                    to = (m.s + FRAME_M).min(len);
                }
            }
        }
        if to - from < 1e-3 {
            continue;
        }
        let n = ((to - from) / PROFILE_STEP_M).ceil().max(1.0) as usize;
        let mut ends: Vec<f64> = (1..=n)
            .map(|i| from + (to - from) * i as f64 / n as f64)
            .collect();
        // Also where the way bends: a piece must not cut its corner.
        let mut s = 0.0;
        for w in e.points.windows(2) {
            s += (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
            if s > from + 0.01 && s < to - 0.01 {
                ends.push(s);
            }
        }
        ends.sort_by(f64::total_cmp);
        let at = |s: f64| (point_dir(&e.points, s).0, e.height_at(s));
        let mut prev = at(from);
        for s in ends {
            let next = at(s);
            if let (Some(ya), Some(yb)) = (prev.1, next.1) {
                out.push(Volume {
                    a: prev.0,
                    b: next.0,
                    ya,
                    yb,
                    half,
                    roof,
                    class: e.class,
                    edge: index,
                });
            }
            prev = next;
        }
    }
    for m in mouths {
        let far = m.approach_m();
        for w in m.road.windows(2).filter(|w| w[1].s <= far + 1e-9) {
            out.push(Volume {
                a: w[0].p,
                b: w[1].p,
                ya: w[0].road_y,
                yb: w[1].road_y,
                half: w[0].half.max(w[1].half),
                roof: Roof::Sky,
                class: e.class,
                edge: index,
            });
        }
    }
    out
}
