//! House meshes (spec §14 Phase 8 T4): walls with procedural façades,
//! roof shapes (flat, gabled, hipped, half-hipped, pyramidal, skillion,
//! mansard, gambrel), eaves and parapets, in three levels of detail.
//!
//! Each building is resolved to a [`HouseSpec`] (`house_style`) and drawn
//! with the building material (`building.wesl`): every face carries its
//! material layer(s) and façade code in the second texture coordinate,
//! (along, up) in metres in the first, its colour (linear) in the vertex
//! colour and the door's bay in the colour's alpha (on walls with windows
//! plus 64 × the building's light seed, [`Paint::light_seed`]: which
//! windows are lit at night, deterministic per building):
//!
//! - `uv_b.x = lower layer + 16 × upper layer` (the upper layer above the
//!   first storey: timber upper floors), on walls with windows plus 2048 ×
//!   the kind of the shutters and 16384 × the kind of the door
//!   (`joinery.wesl`; 0: plain);
//! - `uv_b.y = window + 16 × (storey height in dm + 64 × storeys)`, the
//!   window style + 1 or 0 (no windows: roofs, gables, the far LOD).
//!
//! **Levels of detail** (Bevy `VisibilityRange`, spec §4.5): *near* – per
//! [`NEAR_CHUNK_M`] chunk, up to [`NEAR_END_M`]: overhanging eaves and
//! verges with a roof slab, parapets, chimneys, canopy posts; *mid* – the
//! whole tile merged, up to [`MID_END_M`]: walls and roofs without
//! overhangs, set [`MID_INSET_M`] inside the near mesh; *far* – the whole
//! tile merged from [`FAR_START_M`] on: no windows, no buildings under
//! [`FAR_MIN_AREA_M2`], [`FAR_INSET_M`] inside. Coarser levels sit inside
//! the finer ones, so where two are drawn the finer one hides the other
//! (no z-fighting, no gaps, independent origins).

use bevy::math::{Vec2, Vec3};
use ocw_world::buildings::{Building, RoofShape, triangulate};
use ocw_world::roof_skeleton::{Skeleton, skeleton, triangulate_face};

use crate::house_site::{Lower, Site, WallPlan};
use crate::house_style::{
    BalconySide, DoorKind, Dormer, HouseSpec, Layer, MAX_WINDOW_STYLES, ShutterKind, WindowStyle,
};
use crate::package::MeshArrays;
pub use ocw_world::looks::house_style::{
    TileSpecs, bays, centroid, door_wall, house_specs, house_specs_sited, measure_site,
    outline_area,
};

/// Size of the near-detail chunks (m).
pub const NEAR_CHUNK_M: f32 = 250.0;
/// The near meshes fade out between these distances from their chunk's centre.
pub const NEAR_END_M: [f32; 2] = [330.0, 400.0];
/// The mid meshes fade out between these distances from the tile centre.
pub const MID_END_M: [f32; 2] = [1900.0, 2000.0];
/// The far meshes appear at this distance from the tile centre.
pub const FAR_START_M: f32 = 1300.0;
/// Mid walls and roofs sit this far inside the near ones.
pub const MID_INSET_M: f32 = 0.15;
/// Far walls and roofs sit this far inside.
pub const FAR_INSET_M: f32 = 0.4;
/// Smaller buildings are left out far away (m²).
pub const FAR_MIN_AREA_M2: f32 = 30.0;
/// Roof slab thickness in the near LOD (m).
pub const ROOF_SLAB_M: f32 = 0.18;
/// Gable verges overhang this share of the eaves' overhang.
pub const VERGE_SHARE: f32 = 0.7;

/// Level of detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lod {
    Near,
    Mid,
    Far,
}

impl Lod {
    fn inset(self) -> f32 {
        match self {
            Lod::Near => 0.0,
            Lod::Mid => MID_INSET_M,
            Lod::Far => FAR_INSET_M,
        }
    }
}

/// How a face is painted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paint {
    pub lower: Layer,
    pub upper: Layer,
    /// Linear RGB of the lower layer.
    pub colour: [f32; 3],
    /// Window style + 1 (0: none).
    pub window: u32,
    pub storey_dm: u32,
    pub levels: u32,
    /// Door bay + 1 on this wall (0: none).
    pub door: u32,
    /// The building's light seed (0 … [`LIGHT_SEEDS`] − 1; walls with
    /// windows): its lit windows at night (`building.wesl`,
    /// `building_material::window_light`).
    pub light_seed: u32,
    /// The house's shutters and its door (walls with windows).
    pub shutters: Option<ShutterKind>,
    pub door_kind: DoorKind,
}

/// The number of light seeds (packed into the colour's alpha above the
/// door's bay: exact in an f32).
pub const LIGHT_SEEDS: u32 = 4096;

/// Decodes the colour's alpha (the shader's twin): (door bay + 1, light
/// seed).
pub fn decode_alpha(a: f32) -> (u32, u32) {
    let a = a.round() as u32;
    (a % 64, a / 64)
}

impl Paint {
    pub fn plain(layer: Layer, colour: [f32; 3]) -> Self {
        Self {
            lower: layer,
            upper: layer,
            colour,
            window: 0,
            storey_dm: 0,
            levels: 0,
            door: 0,
            light_seed: 0,
            shutters: None,
            door_kind: DoorKind::Plain,
        }
    }

    pub fn uv_b(&self) -> [f32; 2] {
        let code = |l: Layer| f32::from(l as u8);
        // Storeys always (the upper floors switch material by them), the
        // window style only where windows are drawn.
        let facade = self.window + 16 * (self.storey_dm.min(63) + 64 * self.levels.min(16383));
        let joinery = if self.window > 0 {
            2048 * self.shutters.map_or(0, |s| s as u32) + 16384 * self.door_kind as u32
        } else {
            0
        };
        [
            code(self.lower) + 16.0 * code(self.upper) + joinery as f32,
            facade as f32,
        ]
    }

    pub fn rgba(&self) -> [f32; 4] {
        [
            self.colour[0],
            self.colour[1],
            self.colour[2],
            if self.window > 0 {
                (self.door.min(63) + 64 * (self.light_seed % LIGHT_SEEDS)) as f32
            } else {
                self.door as f32
            },
        ]
    }
}

/// Decodes [`Paint::uv_b`] (the shader's twin): (lower, upper, window,
/// storey height m, storeys).
pub fn decode_uv_b(uv_b: [f32; 2]) -> (u32, u32, u32, f32, u32) {
    let l = uv_b[0].round() as u32;
    let f = uv_b[1].round() as u32;
    (
        l % 16,
        (l / 16) % 16,
        f % 16,
        ((f / 16) % 64) as f32 / 10.0,
        f / (16 * 64),
    )
}

/// The kinds in [`Paint::uv_b`] (the shader's twin): (shutters, door).
pub fn decode_joinery(uv_b: [f32; 2]) -> (u32, u32) {
    let l = uv_b[0].round() as u32;
    ((l / 2048) % 8, (l / 16384) % 16)
}

/// Texture coordinates of a face: `uv = (dot(p − at, u), dot(p − at, v) + v0)`.
#[derive(Debug, Clone, Copy)]
struct UvFrame {
    at: Vec3,
    u: Vec3,
    v: Vec3,
    v0: f32,
}

impl UvFrame {
    fn of(&self, p: Vec3) -> [f32; 2] {
        let d = p - self.at;
        [d.dot(self.u), d.dot(self.v) + self.v0]
    }

    /// A sloped or vertical plane: u along the horizontal `along`, v up the
    /// plane (metres along it).
    fn plane(at: Vec3, along: Vec3, normal: Vec3) -> Self {
        let u = along.with_y(0.0).normalize_or_zero();
        let mut v = normal.cross(u).normalize_or_zero();
        if v.y < 0.0 {
            v = -v;
        }
        Self { at, u, v, v0: 0.0 }
    }

    /// A level face without a direction of its own: world x and z.
    fn flat() -> Self {
        Self {
            at: Vec3::ZERO,
            u: Vec3::X,
            v: Vec3::Z,
            v0: 0.0,
        }
    }

    /// A flat roof over `outline`: along and across its longest wall, from
    /// that wall's first point, so terrace tiles lie square to the house.
    fn flat_roof(outline: &[[f32; 2]]) -> Self {
        let wall = |i: usize| {
            let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
            Vec2::from(b) - Vec2::from(a)
        };
        let longest = (0..outline.len()).max_by(|&i, &j| {
            wall(i)
                .length_squared()
                .total_cmp(&wall(j).length_squared())
        });
        let (at, d) = longest.map_or((Vec2::ZERO, Vec2::X), |i| {
            (
                Vec2::from(outline[i]),
                wall(i).try_normalize().unwrap_or(Vec2::X),
            )
        });
        Self {
            at: Vec3::new(at.x, 0.0, at.y),
            u: Vec3::new(d.x, 0.0, d.y),
            v: Vec3::new(-d.y, 0.0, d.x),
            v0: 0.0,
        }
    }
}

/// Mesh writer relative to an origin.
struct Out<'a> {
    m: &'a mut MeshArrays,
    origin: Vec3,
}

impl Out<'_> {
    /// A convex polygon (fan), turned to face `outward`.
    fn face(&mut self, poly: &[Vec3], outward: Vec3, paint: &Paint, uv: &UvFrame) {
        // Repeated points (a hip that became a pyramid) would leave slivers.
        let mut pts: Vec<Vec3> = Vec::with_capacity(poly.len());
        for p in poly {
            if pts.last().is_none_or(|q| q.distance_squared(*p) > 1e-10) {
                pts.push(*p);
            }
        }
        while pts.len() > 1 && pts[0].distance_squared(pts[pts.len() - 1]) <= 1e-10 {
            pts.pop();
        }
        let poly = pts.as_slice();
        if poly.len() < 3 {
            return;
        }
        let mut n = Vec3::ZERO;
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            n += Vec3::new(
                (a.y - b.y) * (a.z + b.z),
                (a.z - b.z) * (a.x + b.x),
                (a.x - b.x) * (a.y + b.y),
            );
        }
        let n = n.normalize_or_zero();
        if n == Vec3::ZERO {
            return;
        }
        let flip = n.dot(outward) < 0.0;
        let normal = if flip { -n } else { n };
        let base = self.m.positions.len() as u32;
        for p in poly {
            self.m.positions.push((*p - self.origin).to_array());
            self.m.normals.push(normal.to_array());
            self.m.colors.push(paint.rgba());
            self.m.uvs.push(uv.of(*p));
            self.m.uvs_b.push(paint.uv_b());
        }
        for i in 1..poly.len() as u32 - 1 {
            if flip {
                self.m.indices.extend([base, base + i + 1, base + i]);
            } else {
                self.m.indices.extend([base, base + i, base + i + 1]);
            }
        }
    }

    /// Triangles by index into `pts` (a roof face over a polygon), all with
    /// one normal, wound towards it.
    fn poly(
        &mut self,
        pts: &[Vec3],
        tris: &[[usize; 3]],
        normal: Vec3,
        paint: &Paint,
        uv: &UvFrame,
    ) {
        let base = self.m.positions.len() as u32;
        for p in pts {
            self.m.positions.push((*p - self.origin).to_array());
            self.m.normals.push(normal.to_array());
            self.m.colors.push(paint.rgba());
            self.m.uvs.push(uv.of(*p));
            self.m.uvs_b.push(paint.uv_b());
        }
        for t in tris {
            let [a, b, c] = t.map(|i| pts[i]);
            let [i, j, k] = t.map(|i| base + i as u32);
            if (b - a).cross(c - a).dot(normal) >= 0.0 {
                self.m.indices.extend([i, j, k]);
            } else {
                self.m.indices.extend([i, k, j]);
            }
        }
    }

    /// Triangles by index into `pts` (a flat roof), facing up or down.
    fn tris(&mut self, pts: &[Vec3], tris: &[[u32; 3]], up: bool, paint: &Paint, uv: &UvFrame) {
        let normal = if up { Vec3::Y } else { Vec3::NEG_Y };
        for t in tris {
            let base = self.m.positions.len() as u32;
            for &j in t {
                let p = pts[j as usize];
                self.m.positions.push((p - self.origin).to_array());
                self.m.normals.push(normal.to_array());
                self.m.colors.push(paint.rgba());
                self.m.uvs.push(uv.of(p));
                self.m.uvs_b.push(paint.uv_b());
            }
            let [a, b, c] = t.map(|j| pts[j as usize]);
            if ((b - a).cross(c - a).y > 0.0) == up {
                self.m.indices.extend([base, base + 1, base + 2]);
            } else {
                self.m.indices.extend([base, base + 2, base + 1]);
            }
        }
    }
}

/// Offsets a ring (outer counter-clockwise or hole clockwise in (x, z))
/// by `d` into the building (negative: out of it), mitred, the mitre
/// limited to 3 × `d`.
pub fn inset_ring(ring: &[[f32; 2]], d: f32) -> Vec<[f32; 2]> {
    let n = ring.len();
    if n < 3 || d == 0.0 {
        return ring.to_vec();
    }
    let outward = |i: usize| {
        let (a, b) = (Vec2::from(ring[i]), Vec2::from(ring[(i + 1) % n]));
        Vec2::new(b.y - a.y, a.x - b.x).normalize_or_zero()
    };
    (0..n)
        .map(|i| {
            let (n1, n2) = (outward((i + n - 1) % n), outward(i));
            let s = 1.0 + n1.dot(n2);
            let m = if s > 1e-3 {
                (n1 + n2) / s
            } else {
                n2 // a reversal: no mitre
            };
            let m = m.clamp_length_max(3.0);
            (Vec2::from(ring[i]) - m * d).to_array()
        })
        .collect()
}

/// Draws one building at a level of detail into `m` (positions relative
/// to `origin`). `windows` are the shader's window styles (for the bays).
pub fn house_arrays(
    b: &Building,
    h: &HouseSpec,
    lod: Lod,
    windows: &[WindowStyle],
    m: &mut MeshArrays,
    origin: Vec3,
) {
    house_arrays_inset(b, h, None, lod, 0.0, windows, m, origin);
}

/// [`house_arrays`] on a measured site (spec 4.8.11): the base below the
/// ground floor, the window guard, the garage door, basement windows and
/// steps.
pub fn house_arrays_sited(
    b: &Building,
    h: &HouseSpec,
    site: Option<&Site>,
    lod: Lod,
    windows: &[WindowStyle],
    m: &mut MeshArrays,
    origin: Vec3,
) {
    house_arrays_inset(b, h, site, lod, 0.0, windows, m, origin);
}

/// [`house_arrays`] with the walls and roof set `extra` further inside
/// (the parts drawn on top of an outline they do not cover).
#[allow(clippy::too_many_arguments)]
fn house_arrays_inset(
    b: &Building,
    h: &HouseSpec,
    site: Option<&Site>,
    lod: Lod,
    extra: f32,
    windows: &[WindowStyle],
    m: &mut MeshArrays,
    origin: Vec3,
) {
    let mut out = Out { m, origin };
    let inset = lod.inset() + extra;
    let near = lod == Lod::Near;
    let drop = if lod == Lod::Near { 0.0 } else { inset * 0.7 };
    // The outline the near level sees (its roof overhangs it).
    let base: Vec<[f32; 2]> = inset_ring(&b.outline, extra);
    let base_holes: Vec<Vec<[f32; 2]>> = b.holes.iter().map(|r| inset_ring(r, extra)).collect();
    let outline = inset_ring(&b.outline, inset);
    let holes: Vec<Vec<[f32; 2]>> = b.holes.iter().map(|r| inset_ring(r, inset)).collect();
    let eave = h.eave_y - if h.shape.is_pitched() { 0.0 } else { drop };
    // Façade of the walls.
    let window = h
        .window
        .filter(|_| lod != Lod::Far)
        .filter(|w| usize::from(*w) < MAX_WINDOW_STYLES)
        .and_then(|w| windows.get(usize::from(w)).map(|s| (w, s)));
    let storey_dm = (h.storey_h * 10.0).round() as u32;
    let seed = h.seed;
    let light_seed = (seed ^ (seed >> 29) ^ (seed >> 47)) as u32 % LIGHT_SEEDS;
    let wall_paint = |door: u32, has_windows: bool| Paint {
        lower: h.wall.layer,
        upper: h.upper.layer,
        colour: h.wall.colour,
        window: if has_windows {
            window.map_or(0, |(w, _)| u32::from(w) + 1)
        } else {
            0
        },
        storey_dm,
        levels: u32::from(h.levels),
        door,
        light_seed,
        shutters: h.shutters,
        door_kind: h.door,
    };
    // Without a site the door goes on the longest wall (a window style
    // without windows, like the garage's, still has its door); on a site
    // on the wall facing the road (spec 4.8.11).
    // One plan per wall for every level of detail and the world check, from
    // the outline as it is: storeys, steps of the base, windows and the
    // garage door stay where they are when the level changes.
    let plans = crate::house_site::wall_plans(&b.outline, &b.holes, h, windows, site);
    let mut plans = plans.iter().peekable();
    let plinth = h.footing.base.filter(|_| site.is_some() && !h.canopy);
    // Walls (a canopy: the slab's edge; parapets above flat roofs, near).
    let parapet = if near && !h.shape.is_pitched() {
        h.parapet
    } else {
        0.0
    };
    let wall_top = eave + parapet;
    for (ri, ring) in std::iter::once(&outline).chain(&holes).enumerate() {
        let n = ring.len();
        for i in 0..n {
            let (a, c) = (Vec2::from(ring[i]), Vec2::from(ring[(i + 1) % n]));
            let planned = plans.next_if(|p| (p.ring, p.wall) == (ri, i));
            let len = a.distance(c);
            if len < 1e-3 {
                continue;
            }
            let dir = (c - a) / len;
            let outward = Vec3::new(dir.y, 0.0, -dir.x);
            let bare = WallPlan {
                scale: 1.0,
                ..Default::default()
            };
            let (plan, full) = planned.map_or((&bare, len), |p| (&p.plan, p.len));
            let (count, scale) = (plan.count, plan.scale);
            // The plan's metres run along the outline's wall; this level's
            // wall stands a little inside it. `on` is the same place on it.
            let own = if ri == 0 {
                &b.outline
            } else {
                &b.holes[ri - 1]
            };
            let start = Vec2::from(own[i]);
            let off = (a - start).dot(dir);
            let turned = (Vec2::from(own[(i + 1) % n]) - start).dot(dir) <= 0.0;
            let on = |t: f32| {
                if t <= 1e-3 {
                    0.0
                } else if t >= full - 1e-3 {
                    len
                } else if turned {
                    t / full * len
                } else {
                    (t - off).clamp(0.0, len)
                }
            };
            let first = if turned { a } else { a - dir * off };
            let uv = UvFrame {
                at: Vec3::new(first.x, h.ground_y, first.y),
                u: Vec3::new(dir.x, 0.0, dir.y) * scale,
                v: Vec3::Y,
                v0: 0.0,
            };
            let at = |t: f32, y: f32| {
                let p = a + dir * t;
                Vec3::new(p.x, y, p.y)
            };
            // A piece of wall from `t0` to `t1` of the plan (none where this
            // level's shorter wall has no room for it).
            let piece = |t0: f32, t1: f32, y0: f32, y1: f32| {
                let (t0, t1) = (on(t0), on(t1));
                (t1 - t0 > 1e-3).then(|| [at(t0, y0), at(t1, y0), at(t1, y1), at(t0, y1)])
            };
            let ground = site.and_then(|s| s.wall(ri, i));
            let garage = h
                .footing
                .garage
                .filter(|g| ri == 0 && usize::from(g.wall) == i);
            // The base (spec 4.8.11) where the ground lies below the ground
            // floor: from the wall's foot up to it, or to the storeys below.
            let foot = match (plinth, ground) {
                (Some(bs), Some(g))
                    if h.ground_y > h.wall_bottom + 0.01
                        && g.span(0.0, g.len)
                            .is_some_and(|(lo, _)| lo < h.ground_y - 0.02) =>
                {
                    let paint = Paint::plain(bs.surface.layer, bs.surface.colour);
                    // Per side (decision 2026-12-25): the base ends at the
                    // lowest storey this part of the wall shows.
                    for (t0, t1, down) in plan.base_runs(full) {
                        let top = h.base_top(down);
                        if let Some(quad) = piece(t0, t1, h.wall_bottom, top) {
                            out.face(&quad, outward, &paint, &uv);
                        }
                        if near {
                            // The thin ledge line between base and wall.
                            let ledge = Paint::plain(bs.surface.layer, bs.ledge);
                            for span in ledge_spans([t0, t1], top, garage.as_ref()) {
                                cuboid(
                                    &mut out,
                                    at(0.0, 0.0),
                                    Vec3::new(dir.x, 0.0, dir.y),
                                    outward,
                                    span.map(on),
                                    [-0.02, LEDGE_M[1]],
                                    [top - LEDGE_M[0], top],
                                    &ledge,
                                );
                            }
                        }
                    }
                    // The storeys below the ground floor: the ground
                    // floor's wall with an upper storey's windows (storeys
                    // `LOWER_STOREYS - 1`, … of their own faces).
                    let below = UvFrame {
                        v0: crate::house_site::LOWER_STOREYS as f32 * h.lower_storey_m(),
                        ..uv
                    };
                    let mut lower = plan.lower_runs(full);
                    if window.is_none() {
                        // No windows drawn (far): only the steps count.
                        lower = plan
                            .base_runs(full)
                            .into_iter()
                            .filter(|r| r.2 > 0)
                            .map(|(t0, t1, down)| (t0, t1, Lower { down, shown: 0 }))
                            .collect();
                    }
                    for (t0, t1, l) in lower {
                        let split = h.base_top(l.shown);
                        for (y0, y1, windows) in [
                            (h.base_top(l.down), split, false),
                            (split, h.ground_y, true),
                        ] {
                            if y1 - y0 < 0.01 {
                                continue;
                            }
                            let paint = Paint {
                                upper: h.wall.layer,
                                levels: crate::house_site::LOWER_STOREYS,
                                ..wall_paint(0, windows)
                            };
                            if let Some(quad) = piece(t0, t1, y0, y1) {
                                out.face(&quad, outward, &paint, &below);
                            }
                        }
                    }
                    h.ground_y
                }
                _ => h.wall_bottom,
            };
            if count == 0 || window.is_none() {
                let paint = wall_paint(0, false);
                let quad = [
                    at(0.0, foot),
                    at(len, foot),
                    at(len, wall_top),
                    at(0.0, wall_top),
                ];
                out.face(&quad, outward, &paint, &uv);
            } else {
                // Runs of bays: plain wall where the window guard leaves a
                // storey without windows ((c)), the façade above.
                for (k0, k1, first) in plan.runs() {
                    let (t0, _) = crate::house_site::bay_span(full, count, k0);
                    let (_, t1) = crate::house_site::bay_span(full, count, k1 - 1);
                    let split = if first == 0 {
                        foot
                    } else {
                        (h.ground_y + first as f32 * h.storey_h).clamp(foot, wall_top)
                    };
                    if split > foot
                        && let Some(quad) = piece(t0, t1, foot, split)
                    {
                        out.face(&quad, outward, &wall_paint(0, false), &uv);
                    }
                    if split < wall_top
                        && let Some(quad) = piece(t0, t1, split, wall_top)
                    {
                        let paint = wall_paint(plan.door, !h.canopy);
                        out.face(&quad, outward, &paint, &uv);
                    }
                }
            }
            if lod == Lod::Far || site.is_none() {
                continue;
            }
            // Openings in front of the wall: basement windows, the garage
            // door, the steps up to a raised door.
            let frame = window.map_or([0.8; 3], |(_, s)| s.frame);
            let bay_w = full / count.max(1) as f32;
            let [bw, bh, gap] = crate::house_site::BASEMENT_WINDOW_M;
            for &k in &plan.basement {
                let cx = on((k as f32 + 0.5) * bay_w);
                let bw = bw.min(bay_w * 0.6);
                let top = h.base_top(plan.down(k)) - gap;
                panel(
                    &mut out,
                    at(0.0, 0.0),
                    dir,
                    outward,
                    0.015,
                    [cx - bw / 2.0 - 0.06, cx + bw / 2.0 + 0.06],
                    [top - bh - 0.06, top + 0.06],
                    &Paint::plain(Layer::Plaster, frame),
                );
                panel(
                    &mut out,
                    at(0.0, 0.0),
                    dir,
                    outward,
                    0.03,
                    [cx - bw / 2.0, cx + bw / 2.0],
                    [top - bh, top],
                    &Paint::plain(Layer::Glass, [0.03, 0.04, 0.05]),
                );
            }
            if let Some(gd) = garage {
                garage_door(&mut out, at(0.0, 0.0), dir, outward, &gd, on(gd.at_m), near);
            }
            if near
                && plan.door > 0
                && h.footing.raise > 0.08
                && let Some((_, s)) = window
            {
                let mid = (plan.door as f32 - 0.5) * bay_w;
                let cx = on(mid);
                let dw = s.door_width_m / scale + 0.5;
                let low = ground
                    .and_then(|g| g.span(mid - dw / 2.0, mid + dw / 2.0))
                    .map_or(h.ground_y - h.footing.raise, |v| v.0);
                let rise = h.ground_y - low;
                let steps = (rise / 0.17).ceil().clamp(1.0, 4.0) as u32;
                let paint = plinth.map_or(wall_paint(0, false), |bs| {
                    Paint::plain(bs.surface.layer, bs.ledge)
                });
                for j in 0..steps {
                    let top = low + rise * (j + 1) as f32 / steps as f32;
                    let depth = STEP_M * (steps - j) as f32;
                    cuboid(
                        &mut out,
                        at(0.0, 0.0),
                        Vec3::new(dir.x, 0.0, dir.y),
                        outward,
                        [cx - dw / 2.0, cx + dw / 2.0],
                        [0.0, depth],
                        [low - 0.3, top],
                        &paint,
                    );
                }
            }
        }
    }
    let roof_paint = Paint::plain(h.roof.layer, h.roof.colour);
    let flat_uv = UvFrame::flat_roof(&b.outline);
    let gable_paint = Paint::plain(h.upper.layer, h.upper.colour);
    // The roof faces' detail in the mid level (dormers, roof windows).
    let detail = (lod == Lod::Mid).then_some(light_seed);
    let dormer_paints = DormerPaints {
        front: Paint {
            lower: h.upper.layer,
            upper: h.upper.layer,
            colour: h.upper.colour,
            ..wall_paint(0, true)
        },
        window: window.map(|(_, s)| s.clone()),
        cheek: gable_paint,
        roof: roof_paint,
    };
    let mut gable_ends: Vec<usize> = Vec::new();
    match h.shape {
        RoofShape::Flat => {
            if h.canopy {
                // The slab: top, bottom (and posts, near).
                let pts: Vec<Vec3> = outline
                    .iter()
                    .chain(holes.iter().flatten())
                    .map(|p| Vec3::new(p[0], eave, p[1]))
                    .collect();
                let tris = triangulate(&outline, &holes);
                out.tris(&pts, &tris, true, &roof_paint, &flat_uv);
                let under: Vec<Vec3> = pts.iter().map(|p| p.with_y(h.wall_bottom)).collect();
                out.tris(&under, &tris, false, &gable_paint, &flat_uv);
                if near {
                    for p in outline.iter().take(12) {
                        let c = Vec2::from(*p)
                            - (Vec2::from(*p) - centroid(&outline)).normalize_or_zero() * 0.3;
                        post(&mut out, c, b.base_y, h.wall_bottom, 0.12, &gable_paint);
                    }
                }
            } else {
                flat_roof(&mut out, &outline, &holes, eave, &roof_paint, &flat_uv);
                if parapet > 0.0 {
                    parapets(&mut out, &outline, &holes, eave, parapet, &gable_paint);
                }
            }
        }
        RoofShape::Pyramidal
            if !h.skeleton
                && (outline.len() != 4
                    || !matches!(b.roof, ocw_world::buildings::Roof::Gabled { .. })) =>
        {
            let o = if near { h.overhang } else { 0.0 };
            pyramid_on_polygon(&mut out, &outline, eave, h.roof_h, o, &roof_paint, o > 0.0);
        }
        _ if h.skeleton => {
            let gabled = h.shape == RoofShape::Gabled;
            let Some((full, top)) = roof_skeleton(&base, &base_holes, gabled) else {
                // No skeleton for this footprint: a flat roof.
                flat_roof(&mut out, &outline, &holes, eave, &roof_paint, &flat_uv);
                return;
            };
            let slope = h.roof_h / top.max(0.1);
            let rows = h
                .dormers
                .map(|k| skeleton_rows(&full, eave, slope, k))
                .unwrap_or_default();
            gable_ends = (0..b.outline.len()).filter(|&e| full.gable[e]).collect();
            let o = if near { h.overhang } else { 0.0 };
            let shell = (o > 0.0)
                .then(|| {
                    let ring = inset_ring(&base, -o);
                    let hs: Vec<Vec<[f32; 2]>> =
                        base_holes.iter().map(|r| inset_ring(r, -o)).collect();
                    roof_skeleton(&ring, &hs, gabled)
                })
                .flatten();
            let inner = if inset > extra {
                roof_skeleton(&outline, &holes, gabled).map(|(s, _)| s)
            } else {
                Some(full.clone())
            };
            match (shell, inner) {
                (Some((shell, _)), _) if near => {
                    // The gables on the walls, the roof overhanging them.
                    skeleton_roof(
                        &mut out,
                        &full,
                        eave,
                        slope,
                        &SkeletonPaint {
                            roof: &roof_paint,
                            gable: &gable_paint,
                            gables: true,
                            planes: false,
                            slab: false,
                        },
                        &[],
                        None,
                    );
                    skeleton_roof(
                        &mut out,
                        &shell,
                        eave - slope * o,
                        slope,
                        &SkeletonPaint {
                            roof: &roof_paint,
                            gable: &gable_paint,
                            gables: false,
                            planes: true,
                            slab: true,
                        },
                        &[],
                        None,
                    );
                }
                (_, Some(inner)) => skeleton_roof(
                    &mut out,
                    &inner,
                    eave,
                    slope,
                    &SkeletonPaint {
                        roof: &roof_paint,
                        gable: &gable_paint,
                        gables: true,
                        planes: true,
                        slab: false,
                    },
                    &rows,
                    detail,
                ),
                _ => flat_roof(&mut out, &outline, &holes, eave, &roof_paint, &flat_uv),
            }
            if near {
                for (_, row) in &rows {
                    for k in 0..row.count {
                        dormer(&mut out, row, k, &dormer_paints);
                    }
                }
                if h.chimney && h.roof_h > 1.0 {
                    skeleton_chimney(&mut out, &full, eave, slope, h, &gable_paint);
                }
            }
        }
        shape => {
            if outline.len() != 4 {
                return;
            }
            let frame = RectFrame::new(&outline, eave);
            let rows = h
                .dormers
                .map(|k| rect_rows(&base, h, k))
                .unwrap_or_default();
            let o = if near { h.overhang } else { 0.0 };
            rect_roof(
                &mut out,
                &frame,
                shape,
                h.roof_h,
                o,
                &roof_paint,
                &gable_paint,
                near,
                &rows,
                detail,
            );
            if matches!(
                shape,
                RoofShape::Gabled | RoofShape::HalfHipped | RoofShape::Gambrel
            ) {
                gable_ends = vec![1, 3];
            }
            if near {
                for (_, row) in &rows {
                    for k in 0..row.count {
                        dormer(&mut out, row, k, &dormer_paints);
                    }
                }
                if h.chimney && h.roof_h > 1.0 {
                    chimney(&mut out, &frame, h, seed, &gable_paint);
                }
            }
        }
    }
    if near && let Some(side) = h.balcony {
        balconies(&mut out, &base, h, side, &gable_ends);
    }
}

/// A flat roof over the outline and its courtyards.
fn flat_roof(
    out: &mut Out,
    outline: &[[f32; 2]],
    holes: &[Vec<[f32; 2]>],
    eave: f32,
    paint: &Paint,
    uv: &UvFrame,
) {
    let pts: Vec<Vec3> = outline
        .iter()
        .chain(holes.iter().flatten())
        .map(|p| Vec3::new(p[0], eave, p[1]))
        .collect();
    let tris = triangulate(outline, holes);
    out.tris(&pts, &tris, true, paint, uv);
}

/// The ledge line between base and wall: height and depth (m).
pub const LEDGE_M: [f32; 2] = [0.07, 0.04];
/// The dark frame round a garage door (m).
const GARAGE_FRAME_M: f32 = 0.1;

/// The stretches of a wall from `t0` to `t1` metres that carry the ledge
/// whose upper edge is at `top`: all of it but the garage door's width
/// where the ledge would cross the door (it stands further out than the
/// leaf, so it would lie across it).
fn ledge_spans(
    [t0, t1]: [f32; 2],
    top: f32,
    garage: Option<&crate::house_style::GarageDoor>,
) -> Vec<[f32; 2]> {
    let half = |g: &crate::house_style::GarageDoor| g.width_m / 2.0 + GARAGE_FRAME_M;
    match garage
        .filter(|g| top > g.bottom && top - LEDGE_M[0] < g.bottom + g.height_m + GARAGE_FRAME_M)
    {
        None => vec![[t0, t1]],
        Some(g) => [
            [t0, t1.min(g.at_m - half(g))],
            [t0.max(g.at_m + half(g)), t1],
        ]
        .into_iter()
        .filter(|[a, b]| b - a > 0.01)
        .collect(),
    }
}

/// The depth of a step up to a raised door (m).
pub const STEP_M: f32 = 0.3;

/// A flat panel `off` metres in front of a wall (from `origin` along `dir`,
/// facing `outward`): `us` along the wall, `ys` up.
#[allow(clippy::too_many_arguments)]
fn panel(
    out: &mut Out,
    origin: Vec3,
    dir: Vec2,
    outward: Vec3,
    off: f32,
    us: [f32; 2],
    ys: [f32; 2],
    paint: &Paint,
) {
    let d = Vec3::new(dir.x, 0.0, dir.y);
    let p = |u: f32, y: f32| (origin + d * u + outward * off).with_y(y);
    let quad = [
        p(us[0], ys[0]),
        p(us[1], ys[0]),
        p(us[1], ys[1]),
        p(us[0], ys[1]),
    ];
    let uv = UvFrame {
        at: quad[0],
        u: d,
        v: Vec3::Y,
        v0: 0.0,
    };
    out.face(&quad, outward, paint, &uv);
}

/// A garage door or roller shutter (spec 4.8.11) in front of its wall:
/// near, a dark frame, the leaf and its grooves (panels, slats, the wings'
/// gap) and a shutter's box; mid, the leaf alone. `c`: its middle along
/// this level's wall.
fn garage_door(
    out: &mut Out,
    origin: Vec3,
    dir: Vec2,
    outward: Vec3,
    g: &crate::house_style::GarageDoor,
    c: f32,
    near: bool,
) {
    use crate::house_style::GarageKind;
    let (u0, u1) = (c - g.width_m / 2.0, c + g.width_m / 2.0);
    let (y0, y1) = (g.bottom, g.bottom + g.height_m);
    let leaf = Paint::plain(g.surface.layer, g.surface.colour);
    let dark = Paint::plain(Layer::Concrete, [0.05, 0.05, 0.05]);
    if near {
        panel(
            out,
            origin,
            dir,
            outward,
            0.012,
            [u0 - GARAGE_FRAME_M, u1 + GARAGE_FRAME_M],
            [y0, y1 + GARAGE_FRAME_M],
            &dark,
        );
    }
    panel(out, origin, dir, outward, 0.03, [u0, u1], [y0, y1], &leaf);
    if !near {
        return;
    }
    let groove = Paint::plain(g.surface.layer, g.surface.colour.map(|v| v * 0.45));
    match g.kind {
        GarageKind::Sectional => {
            for j in 1..4 {
                let y = y0 + g.height_m * j as f32 / 4.0;
                panel(
                    out,
                    origin,
                    dir,
                    outward,
                    0.035,
                    [u0, u1],
                    [y - 0.015, y + 0.015],
                    &groove,
                );
            }
        }
        GarageKind::Roller => {
            let slats = (g.height_m / 0.2).round() as u32;
            for j in 1..slats {
                let y = y0 + g.height_m * j as f32 / slats as f32;
                panel(
                    out,
                    origin,
                    dir,
                    outward,
                    0.035,
                    [u0, u1],
                    [y - 0.008, y + 0.008],
                    &groove,
                );
            }
            // The box the shutter rolls into.
            let d = Vec3::new(dir.x, 0.0, dir.y);
            cuboid(
                out,
                origin,
                d,
                outward,
                [u0 - 0.05, u1 + 0.05],
                [0.0, 0.22],
                [y1, y1 + 0.28],
                &leaf,
            );
        }
        GarageKind::Swing => {
            panel(
                out,
                origin,
                dir,
                outward,
                0.035,
                [c - 0.015, c + 0.015],
                [y0, y1],
                &groove,
            );
            for y in [y0 + 0.35, y1 - 0.35] {
                panel(
                    out,
                    origin,
                    dir,
                    outward,
                    0.035,
                    [u0 + 0.1, u1 - 0.1],
                    [y - 0.04, y + 0.04],
                    &groove,
                );
            }
        }
    }
}

/// A square post (box without a bottom) from `y0` to `y1`.
fn post(out: &mut Out, c: Vec2, y0: f32, y1: f32, r: f32, paint: &Paint) {
    let corners = [
        c + Vec2::new(-r, -r),
        c + Vec2::new(r, -r),
        c + Vec2::new(r, r),
        c + Vec2::new(-r, r),
    ];
    for i in 0..4 {
        let (a, b) = (corners[i], corners[(i + 1) % 4]);
        let mid = (a + b) / 2.0 - c;
        let q = [
            Vec3::new(a.x, y0, a.y),
            Vec3::new(b.x, y0, b.y),
            Vec3::new(b.x, y1, b.y),
            Vec3::new(a.x, y1, a.y),
        ];
        let uv = UvFrame::plane(q[0], q[1] - q[0], Vec3::new(mid.x, 0.0, mid.y));
        out.face(&q, Vec3::new(mid.x, 0.0, mid.y), paint, &uv);
    }
}

/// Parapets around a flat roof: the walls go on above it (drawn with the
/// walls), here the inner face and the cap.
fn parapets(
    out: &mut Out,
    outline: &[[f32; 2]],
    holes: &[Vec<[f32; 2]>],
    eave: f32,
    p: f32,
    paint: &Paint,
) {
    const T: f32 = 0.25;
    for ring in std::iter::once(&outline.to_vec()).chain(holes) {
        let inner = inset_ring(ring, T);
        let n = ring.len();
        for i in 0..n {
            let j = (i + 1) % n;
            let (a, c) = (Vec2::from(inner[i]), Vec2::from(inner[j]));
            let dir = (c - a).normalize_or_zero();
            // Inner face looks into the building (against the outward normal).
            let inward = -Vec3::new(dir.y, 0.0, -dir.x);
            let q = [
                Vec3::new(a.x, eave, a.y),
                Vec3::new(c.x, eave, c.y),
                Vec3::new(c.x, eave + p, c.y),
                Vec3::new(a.x, eave + p, a.y),
            ];
            let uv = UvFrame::plane(q[0], q[1] - q[0], inward);
            out.face(&q, inward, paint, &uv);
            let (oa, oc) = (Vec2::from(ring[i]), Vec2::from(ring[j]));
            let cap = [
                Vec3::new(oa.x, eave + p, oa.y),
                Vec3::new(oc.x, eave + p, oc.y),
                Vec3::new(c.x, eave + p, c.y),
                Vec3::new(a.x, eave + p, a.y),
            ];
            out.face(&cap, Vec3::Y, paint, &UvFrame::flat());
        }
    }
}

/// A pyramid over a (convex) polygon, apex above the centroid.
fn pyramid_on_polygon(
    out: &mut Out,
    ring: &[[f32; 2]],
    eave: f32,
    height: f32,
    overhang: f32,
    paint: &Paint,
    slab: bool,
) {
    let c = centroid(ring);
    let radius =
        ring.iter().map(|p| Vec2::from(*p).distance(c)).sum::<f32>() / ring.len().max(1) as f32;
    let slope = height / radius.max(0.5);
    let base = if overhang > 0.0 {
        inset_ring(ring, -overhang)
    } else {
        ring.to_vec()
    };
    let y0 = eave - overhang * slope;
    let apex = Vec3::new(c.x, eave + height, c.y);
    let n = base.len();
    for i in 0..n {
        let (a, b) = (Vec2::from(base[i]), Vec2::from(base[(i + 1) % n]));
        let tri = [Vec3::new(a.x, y0, a.y), Vec3::new(b.x, y0, b.y), apex];
        let mid = (a + b) / 2.0 - c;
        let outward = Vec3::new(mid.x, 0.0, mid.y).normalize_or_zero() + Vec3::Y;
        let uv = UvFrame::plane(tri[0], tri[1] - tri[0], outward);
        out.face(&tri, outward, paint, &uv);
        if slab {
            let under: Vec<Vec3> = tri.iter().map(|p| *p - Vec3::Y * ROOF_SLAB_M).collect();
            out.face(&under, -outward, paint, &uv);
            let edge = [tri[0], tri[1], under[1], under[0]];
            out.face(&edge, Vec3::new(mid.x, 0.0, mid.y), paint, &uv);
        }
    }
}

/// The local frame of a rectangular footprint: ridge along `ex` (the first
/// edge), across along `ez`, from corner 0 at the eaves.
#[derive(Debug, Clone, Copy)]
pub struct RectFrame {
    pub c0: Vec2,
    pub ex: Vec2,
    pub ez: Vec2,
    pub len: f32,
    pub width: f32,
    pub eave: f32,
}

impl RectFrame {
    pub fn new(c: &[[f32; 2]], eave: f32) -> Self {
        let (c0, c1, c3) = (Vec2::from(c[0]), Vec2::from(c[1]), Vec2::from(c[3]));
        Self {
            c0,
            ex: (c1 - c0).normalize_or_zero(),
            ez: (c3 - c0).normalize_or_zero(),
            len: c0.distance(c1),
            width: c0.distance(c3),
            eave,
        }
    }

    /// A point at (u along, v across, h above the eaves).
    pub fn at(&self, u: f32, v: f32, h: f32) -> Vec3 {
        let p = self.c0 + self.ex * u + self.ez * v;
        Vec3::new(p.x, self.eave + h, p.y)
    }

    fn dir(&self, u: f32, v: f32) -> Vec3 {
        let d = self.ex * u + self.ez * v;
        Vec3::new(d.x, 0.0, d.y)
    }
}

/// The roof planes and gables of a rectangular footprint as polygons in
/// local (u, v, h) coordinates of a frame `len` × `width`, eaves at h = 0.
/// Returns (roof planes, gable walls) with their outward directions.
#[allow(clippy::type_complexity)]
pub fn roof_polygons(
    shape: RoofShape,
    len: f32,
    width: f32,
    height: f32,
) -> (
    Vec<(Vec<[f32; 3]>, [f32; 2])>,
    Vec<(Vec<[f32; 3]>, [f32; 2])>,
) {
    let (l, w, hh) = (len, width, height);
    let half = w / 2.0;
    // Outward directions in (u, v): roof planes also face up.
    let (front, back, left, right) = ([0.0, -1.0], [0.0, 1.0], [-1.0, 0.0], [1.0, 0.0]);
    let mut roofs: Vec<(Vec<[f32; 3]>, [f32; 2])> = Vec::new();
    let mut gables: Vec<(Vec<[f32; 3]>, [f32; 2])> = Vec::new();
    match shape {
        RoofShape::Flat => {}
        RoofShape::Gabled => {
            roofs.push((
                vec![
                    [0.0, 0.0, 0.0],
                    [l, 0.0, 0.0],
                    [l, half, hh],
                    [0.0, half, hh],
                ],
                front,
            ));
            roofs.push((
                vec![[l, w, 0.0], [0.0, w, 0.0], [0.0, half, hh], [l, half, hh]],
                back,
            ));
            gables.push((vec![[l, 0.0, 0.0], [l, w, 0.0], [l, half, hh]], right));
            gables.push((vec![[0.0, w, 0.0], [0.0, 0.0, 0.0], [0.0, half, hh]], left));
        }
        RoofShape::Hipped | RoofShape::Pyramidal => {
            let k = if shape == RoofShape::Pyramidal {
                l / 2.0
            } else {
                half.min(l / 2.0)
            };
            let (r0, r1) = ([k, half, hh], [l - k, half, hh]);
            roofs.push((vec![[0.0, 0.0, 0.0], [l, 0.0, 0.0], r1, r0], front));
            roofs.push((vec![[l, w, 0.0], [0.0, w, 0.0], r0, r1], back));
            roofs.push((vec![[l, 0.0, 0.0], [l, w, 0.0], r1], right));
            roofs.push((vec![[0.0, w, 0.0], [0.0, 0.0, 0.0], r0], left));
        }
        RoofShape::HalfHipped => {
            // The gables reach 55 % of the height, the hips above them keep
            // the roof's pitch.
            let f = 0.55;
            let k = ((1.0 - f) * half).min(l / 2.0);
            let (e0, e1) = (f * half, w - f * half);
            let (r0, r1) = ([k, half, hh], [l - k, half, hh]);
            roofs.push((
                vec![
                    [0.0, 0.0, 0.0],
                    [l, 0.0, 0.0],
                    [l, e0, f * hh],
                    r1,
                    r0,
                    [0.0, e0, f * hh],
                ],
                front,
            ));
            roofs.push((
                vec![
                    [l, w, 0.0],
                    [0.0, w, 0.0],
                    [0.0, e1, f * hh],
                    r0,
                    r1,
                    [l, e1, f * hh],
                ],
                back,
            ));
            roofs.push((vec![[l, e0, f * hh], [l, e1, f * hh], r1], right));
            roofs.push((vec![[0.0, e1, f * hh], [0.0, e0, f * hh], r0], left));
            gables.push((
                vec![[l, 0.0, 0.0], [l, w, 0.0], [l, e1, f * hh], [l, e0, f * hh]],
                right,
            ));
            gables.push((
                vec![
                    [0.0, w, 0.0],
                    [0.0, 0.0, 0.0],
                    [0.0, e0, f * hh],
                    [0.0, e1, f * hh],
                ],
                left,
            ));
        }
        RoofShape::Skillion => {
            roofs.push((
                vec![[0.0, 0.0, 0.0], [l, 0.0, 0.0], [l, w, hh], [0.0, w, hh]],
                front,
            ));
            gables.push((
                vec![[l, w, 0.0], [0.0, w, 0.0], [0.0, w, hh], [l, w, hh]],
                back,
            ));
            gables.push((vec![[l, 0.0, 0.0], [l, w, 0.0], [l, w, hh]], right));
            gables.push((vec![[0.0, w, 0.0], [0.0, 0.0, 0.0], [0.0, w, hh]], left));
        }
        RoofShape::Mansard => {
            // Steep lower slopes to 65 % of the height over 18 % of the
            // shorter side, then a hipped top.
            let d = 0.18 * w.min(l);
            let h1 = 0.65 * hh;
            let (il, iw) = (l - 2.0 * d, w - 2.0 * d);
            let k = (iw / 2.0).min(il / 2.0);
            let (r0, r1) = ([d + k, half, hh], [l - d - k, half, hh]);
            let (i0, i1, i2, i3) = (
                [d, d, h1],
                [l - d, d, h1],
                [l - d, w - d, h1],
                [d, w - d, h1],
            );
            roofs.push((vec![[0.0, 0.0, 0.0], [l, 0.0, 0.0], i1, i0], front));
            roofs.push((vec![[l, 0.0, 0.0], [l, w, 0.0], i2, i1], right));
            roofs.push((vec![[l, w, 0.0], [0.0, w, 0.0], i3, i2], back));
            roofs.push((vec![[0.0, w, 0.0], [0.0, 0.0, 0.0], i0, i3], left));
            roofs.push((vec![i0, i1, r1, r0], front));
            roofs.push((vec![i2, i3, r0, r1], back));
            roofs.push((vec![i1, i2, r1], right));
            roofs.push((vec![i3, i0, r0], left));
        }
        RoofShape::Gambrel => {
            let d = 0.2 * w;
            let h1 = 0.6 * hh;
            let (b0, b1) = (d, w - d);
            roofs.push((
                vec![[0.0, 0.0, 0.0], [l, 0.0, 0.0], [l, b0, h1], [0.0, b0, h1]],
                front,
            ));
            roofs.push((
                vec![[0.0, b0, h1], [l, b0, h1], [l, half, hh], [0.0, half, hh]],
                front,
            ));
            roofs.push((
                vec![[l, w, 0.0], [0.0, w, 0.0], [0.0, b1, h1], [l, b1, h1]],
                back,
            ));
            roofs.push((
                vec![[l, b1, h1], [0.0, b1, h1], [0.0, half, hh], [l, half, hh]],
                back,
            ));
            gables.push((
                vec![
                    [l, 0.0, 0.0],
                    [l, w, 0.0],
                    [l, b1, h1],
                    [l, half, hh],
                    [l, b0, h1],
                ],
                right,
            ));
            gables.push((
                vec![
                    [0.0, w, 0.0],
                    [0.0, 0.0, 0.0],
                    [0.0, b0, h1],
                    [0.0, half, hh],
                    [0.0, b1, h1],
                ],
                left,
            ));
        }
    }
    (roofs, gables)
}

/// The roof over a rectangle with its gables; with an overhang `o` (near)
/// the roof planes are extended along their own pitch beyond the walls
/// (eaves by `o`, verges by [`VERGE_SHARE`] × `o`) and get a slab.
#[allow(clippy::too_many_arguments)]
fn rect_roof(
    out: &mut Out,
    f: &RectFrame,
    shape: RoofShape,
    height: f32,
    o: f32,
    roof: &Paint,
    gable: &Paint,
    slab: bool,
    rows: &[([f32; 2], RoofRow)],
    detail: Option<u32>,
) {
    // Gables on the walls (no overhang).
    let (_, gables) = roof_polygons(shape, f.len, f.width, height);
    for (poly, dir) in &gables {
        let p: Vec<Vec3> = poly.iter().map(|q| f.at(q[0], q[1], q[2])).collect();
        let outward = f.dir(dir[0], dir[1]);
        let uv = UvFrame {
            at: p[0].with_y(0.0),
            u: (p[1] - p[0]).with_y(0.0).normalize_or_zero(),
            v: Vec3::Y,
            v0: 0.0,
        };
        out.face(&p, outward, gable, &uv);
    }
    // The roof, extended by the overhang along its pitch: the steepest
    // eave slope gives how far the eaves go down.
    let half = f.width / 2.0;
    let slope = match shape {
        RoofShape::Skillion => height / f.width.max(0.1),
        RoofShape::Mansard => 0.65 * height / (0.18 * f.width.min(f.len)).max(0.1),
        RoofShape::Gambrel => 0.6 * height / (0.2 * f.width).max(0.1),
        _ => height / half.max(0.1),
    };
    let gable_ended = matches!(
        shape,
        RoofShape::Gabled | RoofShape::Skillion | RoofShape::Gambrel | RoofShape::HalfHipped
    );
    let (ov, ou) = if gable_ended {
        (o, o * VERGE_SHARE)
    } else {
        (o, o)
    };
    let dy = ov * slope;
    let big = RectFrame {
        c0: f.c0 - f.ex * ou - f.ez * ov,
        len: f.len + 2.0 * ou,
        width: f.width + 2.0 * ov,
        eave: f.eave - dy,
        ..*f
    };
    let rise = match shape {
        RoofShape::Skillion => height + 2.0 * dy,
        _ => height + dy,
    };
    let (roofs, _) = roof_polygons(shape, big.len, big.width, rise);
    for (poly, dir) in &roofs {
        let p: Vec<Vec3> = poly.iter().map(|q| big.at(q[0], q[1], q[2])).collect();
        let outward = big.dir(dir[0], dir[1]) + Vec3::Y;
        let along = if dir[0] == 0.0 {
            f.dir(1.0, 0.0)
        } else {
            f.dir(0.0, 1.0)
        };
        let n = (p[1] - p[0]).cross(p[2] - p[0]);
        let row = rows.iter().find(|(d, _)| d == dir).map(|(_, r)| r);
        let (paint, uv) = match (row, detail) {
            (Some(r), Some(seed)) => (r.paint(roof, seed), r.uv()),
            _ => (
                *roof,
                UvFrame::plane(p[0], along, if n.dot(outward) < 0.0 { -n } else { n }),
            ),
        };
        out.face(&p, outward, &paint, &uv);
        if slab && o > 0.0 {
            let under: Vec<Vec3> = p.iter().map(|q| *q - Vec3::Y * ROOF_SLAB_M).collect();
            out.face(&under, -outward, gable, &uv);
            // The slab's edges (inner ones disappear inside the roof).
            for i in 0..p.len() {
                let j = (i + 1) % p.len();
                let e = [p[i], p[j], under[j], under[i]];
                let mid = (p[i] + p[j]) / 2.0;
                let centre = big.at(big.len / 2.0, big.width / 2.0, 0.0);
                let side = (mid - centre).with_y(0.0);
                out.face(&e, side, gable, &uv);
            }
        }
    }
}

/// A chimney on a pitched roof: a box through the roof near the ridge.
fn chimney(out: &mut Out, f: &RectFrame, h: &HouseSpec, seed: u64, paint: &Paint) {
    let r = crate::house_style::chance(seed, 30);
    let u = f.len * (0.25 + 0.5 * r);
    let v = f.width / 2.0 + 0.6_f32.min(f.width / 4.0);
    let c = f.at(u, v, 0.0);
    let (y0, y1) = (f.eave + h.roof_h * 0.4, f.eave + h.roof_h + 0.9);
    chimney_box(out, Vec2::new(c.x, c.z), f.ex, f.ez, y0, y1, paint);
}

/// A chimney box (0.7 m square, sides along `ex` / `ez`) from `y0` to `y1`.
fn chimney_box(out: &mut Out, c: Vec2, ex: Vec2, ez: Vec2, y0: f32, y1: f32, paint: &Paint) {
    let s = 0.35;
    let c = Vec3::new(c.x, 0.0, c.y);
    let ex = Vec3::new(ex.x, 0.0, ex.y) * s;
    let ez = Vec3::new(ez.x, 0.0, ez.y) * s;
    let corners = [c - ex - ez, c + ex - ez, c + ex + ez, c - ex + ez];
    for i in 0..4 {
        let (a, b) = (corners[i], corners[(i + 1) % 4]);
        let q = [a.with_y(y0), b.with_y(y0), b.with_y(y1), a.with_y(y1)];
        let outward = ((a + b) / 2.0 - c).with_y(0.0);
        let uv = UvFrame::plane(q[0], b - a, outward);
        out.face(&q, outward, paint, &uv);
    }
    let top: Vec<Vec3> = corners.iter().map(|p| p.with_y(y1)).collect();
    out.face(&top, Vec3::Y, paint, &UvFrame::flat());
}

// --- Roofs over polygons (straight skeleton, v3.26) -------------------------

/// The straight skeleton of an outline (`ocw_world::roof_skeleton`), with
/// gables where `gabled` and the ends allow, and its largest offset before
/// the gables (the roof height is slope × that).
pub fn roof_skeleton(
    outline: &[[f32; 2]],
    holes: &[Vec<[f32; 2]>],
    gabled: bool,
) -> Option<(Skeleton, f32)> {
    let ring = |r: &[[f32; 2]]| -> Vec<[f64; 2]> {
        r.iter()
            .map(|p| [f64::from(p[0]), f64::from(p[1])])
            .collect()
    };
    let hs: Vec<Vec<[f64; 2]>> = holes.iter().map(|h| ring(h)).collect();
    let mut sk = skeleton(&ring(outline), &hs)?;
    let top = sk.max_offset as f32;
    if top < 0.3 {
        return None;
    }
    if gabled {
        sk.make_gables();
    }
    Some((sk, top))
}

/// What [`skeleton_roof`] draws, and in what.
struct SkeletonPaint<'a> {
    roof: &'a Paint,
    gable: &'a Paint,
    /// The vertical gables (on the walls).
    gables: bool,
    /// The sloped faces.
    planes: bool,
    /// A slab under the sloped faces with its edges (the near overhang).
    slab: bool,
}

/// The faces of a skeleton roof: sloped faces at `eave + slope × offset`,
/// vertical gables; `rows` give their faces the shader's detail (`detail`:
/// the light seed, mid level).
fn skeleton_roof(
    out: &mut Out,
    sk: &Skeleton,
    eave: f32,
    slope: f32,
    p: &SkeletonPaint,
    rows: &[(usize, RoofRow)],
    detail: Option<u32>,
) {
    let pos = |i: usize| {
        let n = sk.nodes[i];
        Vec3::new(n.p[0] as f32, eave + slope * n.t as f32, n.p[1] as f32)
    };
    let shared: std::collections::HashSet<(usize, usize)> = sk
        .faces
        .iter()
        .enumerate()
        .filter(|(e, _)| !sk.gable[*e])
        .flat_map(|(_, f)| (0..f.len()).map(move |k| (f[k], f[(k + 1) % f.len()])))
        .collect();
    for (e, f) in sk.faces.iter().enumerate() {
        let (a, c) = (sk.nodes[f[0]].p, sk.nodes[f[1]].p);
        let d = Vec2::new((c[0] - a[0]) as f32, (c[1] - a[1]) as f32).normalize_or_zero();
        let n_in = Vec2::new(-d.y, d.x);
        let pts: Vec<Vec3> = f.iter().map(|&i| pos(i)).collect();
        if sk.gable[e] {
            if p.gables {
                let uv = UvFrame {
                    at: pts[0].with_y(0.0),
                    u: Vec3::new(d.x, 0.0, d.y),
                    v: Vec3::Y,
                    v0: 0.0,
                };
                out.face(&pts, Vec3::new(-n_in.x, 0.0, -n_in.y), p.gable, &uv);
            }
            continue;
        }
        if !p.planes {
            continue;
        }
        let normal = Vec3::new(-slope * n_in.x, 1.0, -slope * n_in.y).normalize();
        let plan: Vec<[f64; 2]> = f.iter().map(|&i| sk.nodes[i].p).collect();
        let tris = triangulate_face(&plan);
        let row = rows.iter().find(|(re, _)| *re == e).map(|(_, r)| r);
        let (paint, uv) = match (row, detail) {
            (Some(r), Some(seed)) => (r.paint(p.roof, seed), r.uv()),
            _ => (
                *p.roof,
                UvFrame::plane(pts[0], Vec3::new(d.x, 0.0, d.y), normal),
            ),
        };
        out.poly(&pts, &tris, normal, &paint, &uv);
        if p.slab {
            let under: Vec<Vec3> = pts.iter().map(|q| *q - Vec3::Y * ROOF_SLAB_M).collect();
            out.poly(&under, &tris, -normal, p.gable, &uv);
            let centre = pts.iter().copied().sum::<Vec3>() / pts.len() as f32;
            for k in 0..f.len() {
                let (i, j) = (f[k], f[(k + 1) % f.len()]);
                if shared.contains(&(j, i)) {
                    continue; // inside the roof
                }
                let (pa, pb) = (pts[k], pts[(k + 1) % f.len()]);
                let edge = [
                    pa,
                    pb,
                    pb - Vec3::Y * ROOF_SLAB_M,
                    pa - Vec3::Y * ROOF_SLAB_M,
                ];
                let side = ((pa + pb) / 2.0 - centre).with_y(0.0);
                out.face(&edge, side, p.gable, &uv);
            }
        }
    }
}

/// A chimney on a skeleton roof: near the highest node, on the side of the
/// longest eave.
fn skeleton_chimney(
    out: &mut Out,
    sk: &Skeleton,
    eave: f32,
    slope: f32,
    h: &HouseSpec,
    paint: &Paint,
) {
    let Some(e) = (0..sk.faces.len())
        .filter(|e| !sk.gable[*e])
        .max_by(|x, y| {
            let len = |e: usize| {
                let f = &sk.faces[e];
                let (a, b) = (sk.nodes[f[0]].p, sk.nodes[f[1]].p);
                (b[0] - a[0]).hypot(b[1] - a[1])
            };
            len(*x).total_cmp(&len(*y)).then(y.cmp(x))
        })
    else {
        return;
    };
    let f = &sk.faces[e];
    let Some(&top) = f
        .iter()
        .max_by(|x, y| sk.nodes[**x].t.total_cmp(&sk.nodes[**y].t))
    else {
        return;
    };
    let (a, b) = (sk.nodes[f[0]].p, sk.nodes[f[1]].p);
    let d = Vec2::new((b[0] - a[0]) as f32, (b[1] - a[1]) as f32).normalize_or_zero();
    let n_in = Vec2::new(-d.y, d.x);
    let n = sk.nodes[top];
    let back = (0.6_f32).min(n.t as f32 / 2.0);
    let c = Vec2::new(n.p[0] as f32, n.p[1] as f32) - n_in * back;
    let y_top = eave + slope * n.t as f32 + 0.9;
    chimney_box(out, c, d, n_in, eave + h.roof_h * 0.4, y_top, paint);
}

// --- Dormers and roof windows (v3.26) ---------------------------------------

/// The front wall of a dormer above the roof (m).
pub const DORMER_FRONT_M: f32 = 1.45;
/// Dormers reach this far into the roof below its surface (m).
pub const DORMER_SINK_M: f32 = 0.12;
/// A shed dormer's slope as a share of the roof's.
pub const SHED_SLOPE: f32 = 0.25;
/// A roof window: width and length up the slope (m).
pub const ROOF_WINDOW_M: [f32; 2] = [0.8, 1.2];
/// The window code of the roof faces' detail in the shader (dormers and
/// roof windows painted in the mid level; one past the window styles).
pub const ROOF_DETAIL: u32 = 15;

/// The width of a dormer (or roof window) of a kind (m).
pub fn dormer_width(k: Dormer) -> f32 {
    match k {
        Dormer::Gabled => 1.8,
        Dormer::Shed => 2.6,
        Dormer::Window => ROOF_WINDOW_M[0],
    }
}

/// The kind's code in the roof detail (the shader's twin).
pub fn dormer_code(k: Dormer) -> u32 {
    match k {
        Dormer::Window => 1,
        Dormer::Gabled => 2,
        Dormer::Shed => 3,
    }
}

/// Dormers or roof windows in a row on one roof plane, planned on the
/// outline without insets so that every level puts them in one place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoofRow {
    pub kind: Dormer,
    /// The point of the eave line (at the eaves' height) where the first
    /// cell starts.
    pub at: Vec3,
    /// Along the eave and into the house (horizontal unit vectors).
    pub along: Vec3,
    pub inward: Vec3,
    /// Rise per horizontal metre.
    pub slope: f32,
    /// The fronts (a roof window's foot) this far from the eave line.
    pub front: f32,
    /// The same up the slope, in dm (exact: the shader's code).
    pub up_dm: u32,
    pub count: u32,
    /// Cell size along the eave in dm; the first centre half a cell in.
    pub spacing_dm: u32,
}

impl RoofRow {
    pub fn spacing(&self) -> f32 {
        self.spacing_dm as f32 / 10.0
    }

    /// The centre of cell `k` on the eave line.
    pub fn centre(&self, k: u32) -> Vec3 {
        self.at + self.along * ((k as f32 + 0.5) * self.spacing())
    }

    /// The uv frame of its roof face: u along the eave from `at`, v up the
    /// slope from the eave line.
    fn uv(&self) -> UvFrame {
        UvFrame {
            at: self.at,
            u: self.along,
            v: (self.inward + Vec3::Y * self.slope).normalize(),
            v0: 0.0,
        }
    }

    /// Its roof face's paint for the shader's detail: window code
    /// [`ROOF_DETAIL`], the storey field the foot up the slope (dm), the
    /// levels field kind + 4 × count + 64 × spacing (dm).
    fn paint(&self, roof: &Paint, light_seed: u32) -> Paint {
        Paint {
            window: ROOF_DETAIL,
            storey_dm: self.up_dm,
            levels: self.code(),
            light_seed,
            ..*roof
        }
    }

    pub fn code(&self) -> u32 {
        dormer_code(self.kind) + 4 * self.count.min(15) + 64 * self.spacing_dm.min(127)
    }
}

/// The parts of the line at depth `d` inside a polygon in (u, d).
fn section(poly: &[[f32; 2]], d: f32) -> Vec<(f32, f32)> {
    let n = poly.len();
    let mut xs: Vec<f32> = (0..n)
        .filter_map(|i| {
            let (a, b) = (poly[i], poly[(i + 1) % n]);
            ((a[1] > d) != (b[1] > d)).then(|| a[0] + (d - a[1]) / (b[1] - a[1]) * (b[0] - a[0]))
        })
        .collect();
    xs.sort_by(f32::total_cmp);
    xs.as_chunks::<2>().0.iter().map(|c| (c[0], c[1])).collect()
}

fn longest(v: Vec<(f32, f32)>) -> Option<(f32, f32)> {
    v.into_iter()
        .max_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0)))
}

/// Plans a row of dormers (or roof windows) on a roof plane given as a
/// polygon in (u along its eave, d horizontally into the house) rising at
/// `slope`: (first cell's start u, front d, front up the slope in dm,
/// count, cell size in dm); `None` where none fits under the ridge.
pub fn plan_row(poly: &[[f32; 2]], slope: f32, kind: Dormer) -> Option<(f32, f32, u32, u32, u32)> {
    if slope < 0.35 || poly.len() < 3 {
        return None;
    }
    let depth = poly.iter().map(|p| p[1]).fold(0.0, f32::max);
    if depth < 2.5 {
        return None;
    }
    let k = (1.0 + slope * slope).sqrt();
    let up = ((0.3 * depth).clamp(0.9, 3.5) * k * 10.0).round().min(63.0);
    let front = up / 10.0 / k;
    let w = dormer_width(kind);
    let back = match kind {
        Dormer::Gabled => {
            let top = slope * front + DORMER_FRONT_M + w / 2.0 * slope.max(0.6);
            (top + DORMER_SINK_M) / slope
        }
        Dormer::Shed => front + (DORMER_FRONT_M + DORMER_SINK_M) / (slope * (1.0 - SHED_SLOPE)),
        Dormer::Window => front + ROOF_WINDOW_M[1] / k,
    };
    if back > depth - 0.3 {
        return None;
    }
    let (a0, a1) = longest(section(poly, front))?;
    let (b0, b1) = longest(section(poly, back))?;
    let (u0, u1) = (a0.max(b0) + 0.4, a1.min(b1) - 0.4);
    let usable = u1 - u0;
    if usable < w + 0.2 {
        return None;
    }
    let pitch = match kind {
        Dormer::Gabled => (w + 1.6).max(3.2),
        Dormer::Shed => w + 1.8,
        Dormer::Window => 2.2,
    };
    let cap = if kind == Dormer::Window { 6 } else { 4 };
    let n = ((usable / pitch).floor() as u32).clamp(1, cap);
    let cell = if n == 1 { usable.min(pitch) } else { pitch };
    let spacing_dm = ((cell * 10.0).floor() as u32).min(127);
    let start = u0 + (usable - n as f32 * spacing_dm as f32 / 10.0) / 2.0;
    Some((start, front, up as u32, n, spacing_dm))
}

/// The rows on a rectangular roof (gabled, hipped, half-hipped): one on
/// each long side where they fit; tagged with the plane's direction in
/// the frame (front `[0, −1]`, back `[0, 1]`).
pub fn rect_rows(outline: &[[f32; 2]], h: &HouseSpec, kind: Dormer) -> Vec<([f32; 2], RoofRow)> {
    if outline.len() != 4
        || !matches!(
            h.shape,
            RoofShape::Gabled | RoofShape::Hipped | RoofShape::HalfHipped
        )
    {
        return Vec::new();
    }
    let f = RectFrame::new(outline, h.eave_y);
    let slope = h.roof_h / (f.width / 2.0).max(0.1);
    let (roofs, _) = roof_polygons(h.shape, f.len, f.width, h.roof_h);
    let mut out = Vec::new();
    for (poly, dir) in roofs {
        let back = match dir {
            [0.0, -1.0] => false,
            [0.0, 1.0] => true,
            _ => continue,
        };
        let ud: Vec<[f32; 2]> = poly
            .iter()
            .map(|q| {
                if back {
                    [f.len - q[0], f.width - q[1]]
                } else {
                    [q[0], q[1]]
                }
            })
            .collect();
        let Some((start, front, up_dm, count, spacing_dm)) = plan_row(&ud, slope, kind) else {
            continue;
        };
        let (at, along, inward) = if back {
            (
                f.at(f.len - start, f.width, 0.0),
                -f.dir(1.0, 0.0),
                -f.dir(0.0, 1.0),
            )
        } else {
            (f.at(start, 0.0, 0.0), f.dir(1.0, 0.0), f.dir(0.0, 1.0))
        };
        out.push((
            dir,
            RoofRow {
                kind,
                at,
                along,
                inward,
                slope,
                front,
                up_dm,
                count,
                spacing_dm,
            },
        ));
    }
    out
}

/// The rows on a skeleton roof: one per sloped face over an eave of at
/// least 5 m, by the face's edge.
pub fn skeleton_rows(sk: &Skeleton, eave: f32, slope: f32, kind: Dormer) -> Vec<(usize, RoofRow)> {
    let mut out = Vec::new();
    for (e, f) in sk.faces.iter().enumerate() {
        if sk.gable[e] {
            continue;
        }
        let (a, b) = (sk.nodes[f[0]].p, sk.nodes[f[1]].p);
        let len = (b[0] - a[0]).hypot(b[1] - a[1]) as f32;
        if len < 5.0 {
            continue;
        }
        let d = Vec2::new((b[0] - a[0]) as f32, (b[1] - a[1]) as f32) / len;
        let n_in = Vec2::new(-d.y, d.x);
        let a2 = Vec2::new(a[0] as f32, a[1] as f32);
        let ud: Vec<[f32; 2]> = f
            .iter()
            .map(|&i| {
                let n = sk.nodes[i];
                let q = Vec2::new(n.p[0] as f32, n.p[1] as f32) - a2;
                [q.dot(d), n.t as f32]
            })
            .collect();
        let Some((start, front, up_dm, count, spacing_dm)) = plan_row(&ud, slope, kind) else {
            continue;
        };
        let at = a2 + d * start;
        out.push((
            e,
            RoofRow {
                kind,
                at: Vec3::new(at.x, eave, at.y),
                along: Vec3::new(d.x, 0.0, d.y),
                inward: Vec3::new(n_in.x, 0.0, n_in.y),
                slope,
                front,
                up_dm,
                count,
                spacing_dm,
            },
        ));
    }
    out
}

/// How dormers are painted.
struct DormerPaints {
    /// The front wall with the house's window style (one storey).
    front: Paint,
    window: Option<WindowStyle>,
    cheek: Paint,
    roof: Paint,
}

/// Dormer `k` of a row (near level): a closed solid standing on the roof
/// (its bottom just under the roof surface, inside the house); a roof
/// window: a glazed panel a little above the slope.
fn dormer(out: &mut Out, row: &RoofRow, k: u32, p: &DormerPaints) {
    let c = row.centre(k);
    let s = row.slope;
    let w = dormer_width(row.kind) / 2.0;
    let at = |u: f32, d: f32, y: f32| c + row.along * u + row.inward * d + Vec3::Y * y;
    let df = row.front;
    let pf = s * df;
    let normal = (Vec3::Y - row.inward * s).normalize();
    let out_d = -row.inward;
    let up_slope = (row.inward + Vec3::Y * s).normalize();
    if row.kind == Dormer::Window {
        let len = ROOF_WINDOW_M[1];
        let base = [
            at(-w, df, pf),
            at(w, df, pf),
            at(w, df, pf) + up_slope * len,
            at(-w, df, pf) + up_slope * len,
        ];
        let top: Vec<Vec3> = base.iter().map(|q| *q + normal * 0.08).collect();
        let low: Vec<Vec3> = base.iter().map(|q| *q - normal * 0.03).collect();
        let glass = Paint::plain(Layer::Glass, [0.02, 0.025, 0.03]);
        let frame = Paint::plain(Layer::Metal, [0.05, 0.05, 0.055]);
        out.face(
            &top,
            normal,
            &glass,
            &UvFrame::plane(top[0], row.along, normal),
        );
        let centre = (base[0] + base[2]) / 2.0;
        for i in 0..4 {
            let j = (i + 1) % 4;
            let q = [low[i], low[j], top[j], top[i]];
            let side = ((base[i] + base[j]) / 2.0 - centre).normalize_or_zero();
            out.face(&q, side, &frame, &UvFrame::plane(q[0], q[1] - q[0], side));
        }
        return;
    }
    let y1 = pf + DORMER_FRONT_M;
    let sink = DORMER_SINK_M;
    let (fbl, fbr) = (at(-w, df, pf - sink), at(w, df, pf - sink));
    let (ftl, ftr) = (at(-w, df, y1), at(w, df, y1));
    // The front: one window from the house's style, centred, its top a
    // little under the dormer's eave.
    let front_uv = |front: &[Vec3]| -> (Paint, UvFrame) {
        match &p.window {
            Some(ws) => {
                let storey = ws.sill_m + ws.height_m + 0.3;
                let paint = Paint {
                    storey_dm: (storey * 10.0).ceil().min(63.0) as u32,
                    levels: 1,
                    door: 0,
                    ..p.front
                };
                let y_at = c.y + y1 - 0.25 - (ws.sill_m + ws.height_m);
                (
                    paint,
                    UvFrame {
                        at: fbl.with_y(y_at),
                        u: row.along * (ws.bay_m / (2.0 * w)),
                        v: Vec3::Y,
                        v0: 0.0,
                    },
                )
            }
            None => (
                Paint {
                    window: 0,
                    ..p.front
                },
                UvFrame::plane(front[0], row.along, out_d),
            ),
        }
    };
    match row.kind {
        Dormer::Gabled => {
            let r = w * s.max(0.6);
            let yr = y1 + r;
            let rf = at(0.0, df, yr);
            let dv = (y1 + sink) / s;
            let drb = (yr + sink) / s;
            let (vl, vr) = (at(-w, dv, y1), at(w, dv, y1));
            let rb = at(0.0, drb, yr);
            let front = [fbl, fbr, ftr, rf, ftl];
            let (fp, fuv) = front_uv(&front);
            out.face(&front, out_d, &fp, &fuv);
            let side_uv = |q: Vec3, n: Vec3| UvFrame::plane(q, row.inward, n);
            out.face(
                &[fbl, ftl, vl],
                -row.along,
                &p.cheek,
                &side_uv(fbl, -row.along),
            );
            out.face(
                &[fbr, vr, ftr],
                row.along,
                &p.cheek,
                &side_uv(fbr, row.along),
            );
            let nl = -row.along + Vec3::Y;
            let nr = row.along + Vec3::Y;
            out.face(
                &[ftl, rf, rb, vl],
                nl,
                &p.roof,
                &UvFrame::plane(ftl, row.inward, nl),
            );
            out.face(
                &[ftr, vr, rb, rf],
                nr,
                &p.roof,
                &UvFrame::plane(ftr, row.inward, nr),
            );
            out.face(&[fbl, vl, rb, vr, fbr], -normal, &p.cheek, &UvFrame::flat());
        }
        Dormer::Shed => {
            let sd = SHED_SLOPE * s;
            let db = df + (DORMER_FRONT_M + sink) / (s - sd);
            let yb = y1 + sd * (db - df);
            let (bl, br) = (at(-w, db, yb), at(w, db, yb));
            let front = [fbl, fbr, ftr, ftl];
            let (fp, fuv) = front_uv(&front);
            out.face(&front, out_d, &fp, &fuv);
            let side_uv = |q: Vec3, n: Vec3| UvFrame::plane(q, row.inward, n);
            out.face(
                &[fbl, ftl, bl],
                -row.along,
                &p.cheek,
                &side_uv(fbl, -row.along),
            );
            out.face(
                &[fbr, br, ftr],
                row.along,
                &p.cheek,
                &side_uv(fbr, row.along),
            );
            let up = (Vec3::Y - row.inward * sd).normalize();
            out.face(
                &[ftl, ftr, br, bl],
                up,
                &p.roof,
                &UvFrame::plane(ftl, row.along, up),
            );
            out.face(&[fbl, bl, br, fbr], -normal, &p.cheek, &UvFrame::flat());
        }
        Dormer::Window => {}
    }
}

// --- Balconies (v3.26) ------------------------------------------------------

/// A balcony's depth out of the wall (m).
pub const BALCONY_DEPTH_M: f32 = 1.1;
/// Its railing's height above the floor (m).
pub const BALCONY_RAIL_M: f32 = 1.0;

/// A box over `base + u·[u0, u1] + n·[n0, n1]` from `y0` to `y1` (`u`, `n`
/// horizontal unit vectors, `n = u` turned to the right: (u.z, −u.x)).
#[allow(clippy::too_many_arguments)]
fn cuboid(
    out: &mut Out,
    base: Vec3,
    u: Vec3,
    n: Vec3,
    us: [f32; 2],
    ns: [f32; 2],
    ys: [f32; 2],
    paint: &Paint,
) {
    let p = |i: usize, j: usize, y: f32| (base + u * us[i] + n * ns[j]).with_y(y);
    let ring = [(0, 0), (1, 0), (1, 1), (0, 1)];
    for k in 0..4 {
        let ((i0, j0), (i1, j1)) = (ring[k], ring[(k + 1) % 4]);
        let q = [
            p(i0, j0, ys[0]),
            p(i1, j1, ys[0]),
            p(i1, j1, ys[1]),
            p(i0, j0, ys[1]),
        ];
        let mid = (q[0] + q[1]) / 2.0;
        let centre = (p(0, 0, 0.0) + p(1, 1, 0.0)) / 2.0;
        let side = (mid - centre).with_y(0.0);
        out.face(&q, side, paint, &UvFrame::plane(q[0], q[1] - q[0], side));
    }
    let top: Vec<Vec3> = ring.iter().map(|&(i, j)| p(i, j, ys[1])).collect();
    out.face(&top, Vec3::Y, paint, &UvFrame::flat());
    let bottom: Vec<Vec3> = ring.iter().map(|&(i, j)| p(i, j, ys[0])).collect();
    out.face(&bottom, Vec3::NEG_Y, paint, &UvFrame::flat());
}

/// The wall a balcony runs along: on a gable end (`gable_ends`, else the
/// short walls) or an eave side (the long walls); of those the one facing
/// south the most (z is south), then the longer.
pub fn balcony_wall(
    outline: &[[f32; 2]],
    side: BalconySide,
    gable_ends: &[usize],
) -> Option<usize> {
    let n = outline.len();
    let wall = |i: usize| {
        let (a, c) = (Vec2::from(outline[i]), Vec2::from(outline[(i + 1) % n]));
        let len = a.distance(c);
        let dir = (c - a) / len.max(1e-6);
        (len, Vec2::new(dir.y, -dir.x))
    };
    let longest = (0..n).map(|i| wall(i).0).fold(0.0, f32::max);
    let candidates: Vec<usize> = (0..n)
        .filter(|&i| {
            let (len, _) = wall(i);
            match side {
                BalconySide::Gable if !gable_ends.is_empty() => {
                    gable_ends.contains(&i) && len >= 4.0
                }
                BalconySide::Gable => len >= 4.0 && len < 0.8 * longest,
                BalconySide::Long => len >= 6.0 && len >= 0.8 * longest && !gable_ends.contains(&i),
            }
        })
        .collect();
    candidates.into_iter().max_by(|&i, &j| {
        let (li, ni) = wall(i);
        let (lj, nj) = wall(j);
        (ni.y + 0.01 * li)
            .total_cmp(&(nj.y + 0.01 * lj))
            .then(j.cmp(&i))
    })
}

/// Timber balconies on the upper storeys (near level): a slab and a
/// boarded railing along one wall, on each upper floor that has room
/// below the eaves (on a gable end also inside the gable, as wide as the
/// gable is there), at most two.
fn balconies(
    out: &mut Out,
    outline: &[[f32; 2]],
    h: &HouseSpec,
    side: BalconySide,
    gable_ends: &[usize],
) {
    let Some(i) = balcony_wall(outline, side, gable_ends) else {
        return;
    };
    let n = outline.len();
    let (a, c) = (Vec2::from(outline[i]), Vec2::from(outline[(i + 1) % n]));
    let len = a.distance(c);
    let dir = (c - a) / len;
    let u = Vec3::new(dir.x, 0.0, dir.y);
    let nrm = Vec3::new(dir.y, 0.0, -dir.x);
    let base = Vec3::new(a.x, 0.0, a.y);
    let timber = if h.upper.layer == Layer::Timber {
        h.upper.colour
    } else {
        Layer::Timber.fallback_colour()
    };
    let paint = Paint::plain(Layer::Timber, timber.map(|v| v * 0.8));
    let in_gable = gable_ends.contains(&i) && h.shape.is_pitched();
    let mut drawn = 0;
    for k in 1..u32::from(h.levels).max(1) + 1 {
        if drawn == 2 {
            break;
        }
        let y = h.ground_y + k as f32 * h.storey_h;
        let head = y + 2.3;
        // How wide the wall is at head height.
        let width = if head <= h.eave_y {
            len
        } else if in_gable && h.roof_h > 0.0 {
            len * (1.0 - (head - h.eave_y) / h.roof_h)
        } else {
            0.0
        };
        let margin = 0.3;
        let span = match side {
            BalconySide::Gable => width - 2.0 * margin,
            BalconySide::Long => (width - 2.0 * margin).min(14.0),
        };
        if span < 2.5 {
            continue;
        }
        let u0 = (len - span) / 2.0;
        let us = [u0, u0 + span];
        let d = BALCONY_DEPTH_M;
        cuboid(out, base, u, nrm, us, [-0.05, d], [y - 0.14, y], &paint);
        let t = 0.06;
        let top = y + BALCONY_RAIL_M;
        cuboid(out, base, u, nrm, us, [d - t, d], [y, top], &paint);
        cuboid(
            out,
            base,
            u,
            nrm,
            [us[0], us[0] + t],
            [0.0, d - t],
            [y, top],
            &paint,
        );
        cuboid(
            out,
            base,
            u,
            nrm,
            [us[1] - t, us[1]],
            [0.0, d - t],
            [y, top],
            &paint,
        );
        drawn += 1;
    }
}

/// The visibility ranges of the near, mid and far meshes (from their
/// origins): near fades out over [`NEAR_END_M`], mid over [`MID_END_M`],
/// far appears at [`FAR_START_M`]. Coverage: wherever a tile is closer
/// than [`FAR_START_M`] its mid mesh is drawn; the near chunks only add
/// detail on top.
pub fn lod_ranges() -> [bevy::camera::visibility::VisibilityRange; 3] {
    lod_ranges_scaled(1.0)
}

/// [`lod_ranges`] with every distance times `scale` (the quality preset's
/// house LOD scale, spec §14 Phase 10 B7; 1: as above). The coverage rule
/// holds at any scale.
pub fn lod_ranges_scaled(scale: f32) -> [bevy::camera::visibility::VisibilityRange; 3] {
    use bevy::camera::visibility::VisibilityRange;
    let s = |m: f32| m * scale;
    [
        VisibilityRange {
            start_margin: 0.0..0.0,
            end_margin: s(NEAR_END_M[0])..s(NEAR_END_M[1]),
            use_aabb: false,
        },
        VisibilityRange {
            start_margin: 0.0..0.0,
            end_margin: s(MID_END_M[0])..s(MID_END_M[1]),
            use_aabb: false,
        },
        VisibilityRange::abrupt(s(FAR_START_M), f32::MAX),
    ]
}

/// One house mesh with the point it is placed at (the distance for its
/// level of detail is measured from there).
#[derive(Default)]
pub struct HousePart {
    pub origin: [f32; 3],
    pub mesh: MeshArrays,
}

/// The houses of a tile in their levels of detail.
#[derive(Default)]
pub struct HouseMeshes {
    /// Per [`NEAR_CHUNK_M`] chunk with buildings.
    pub near: Vec<HousePart>,
    /// In place of `near`: what its chunks are made of near a camera
    /// ([`crate::package::TileLook::lean`], [`crate::lazy_houses`]).
    pub near_lazy: Option<NearHouses>,
    pub mid: Option<HousePart>,
    pub far: Option<HousePart>,
}

impl HouseMeshes {
    /// Triangles of the near (all chunks), mid and far meshes.
    pub fn triangles(&self) -> [usize; 3] {
        [
            self.near.iter().map(|p| p.mesh.indices.len() / 3).sum(),
            self.mid.as_ref().map_or(0, |p| p.mesh.indices.len() / 3),
            self.far.as_ref().map_or(0, |p| p.mesh.indices.len() / 3),
        ]
    }

    pub fn is_empty(&self) -> bool {
        self.triangles() == [0, 0, 0] && self.near_lazy.is_none()
    }
}

/// Parts drawn on top of an outline they do not cover sit this far inside
/// their own walls (no z-fighting where their walls meet the outline's).
pub const PART_INSET_M: f32 = 0.05;

/// Building `j` of `buildings` as what is drawn of it: itself, its parts,
/// or itself with the parts on top.
fn draw_building(
    buildings: &[Building],
    specs: &TileSpecs,
    j: usize,
    lod: Lod,
    m: &mut MeshArrays,
    origin: Vec3,
) {
    let windows = &crate::house_style::STYLES.windows;
    let b = &buildings[j];
    let parts = specs.parts.get(j).map(Vec::as_slice).unwrap_or(&[]);
    let whole = b.parts.cover && parts.len() == b.parts.list.len() && !parts.is_empty();
    if !whole {
        let site = specs.site(j);
        house_arrays_inset(b, &specs.specs[j], site, lod, 0.0, windows, m, origin);
    }
    let extra = if whole { 0.0 } else { PART_INSET_M };
    for (k, (p, h)) in b.parts.list.iter().zip(parts).enumerate() {
        let site = specs.part_site(j, k);
        house_arrays_inset(p, h, site, lod, extra, windows, m, origin);
    }
}

/// The ground height a group of buildings is placed at.
fn mean_y<'a>(list: impl Iterator<Item = &'a Building>) -> f32 {
    let (s, c) = list.fold((0.0, 0), |(s, c), b| (s + b.base_y, c + 1));
    s / c.max(1) as f32
}

/// The buildings of each near chunk, with the point its mesh is placed at
/// (`tile_origin` and `size` as [`tile_houses`]'s).
fn near_chunks(
    buildings: &[Building],
    tile_origin: [f32; 2],
    size: f32,
) -> Vec<([f32; 3], Vec<u32>)> {
    let n = (size / NEAR_CHUNK_M).ceil().max(1.0) as usize;
    let chunk_of = |b: &Building| {
        let c = centroid(&b.outline);
        let i = (((c.x - tile_origin[0]) / NEAR_CHUNK_M).floor().max(0.0) as usize).min(n - 1);
        let k = (((c.y - tile_origin[1]) / NEAR_CHUNK_M).floor().max(0.0) as usize).min(n - 1);
        k * n + i
    };
    let mut chunks: Vec<Vec<u32>> = vec![Vec::new(); n * n];
    for (j, b) in buildings.iter().enumerate() {
        chunks[chunk_of(b)].push(j as u32);
    }
    chunks
        .into_iter()
        .enumerate()
        .filter(|(_, list)| !list.is_empty())
        .map(|(ci, list)| {
            let (i, k) = (ci % n, ci / n);
            let origin = [
                tile_origin[0] + (i as f32 + 0.5) * NEAR_CHUNK_M,
                mean_y(list.iter().map(|&j| &buildings[j as usize])),
                tile_origin[1] + (k as f32 + 0.5) * NEAR_CHUNK_M,
            ];
            (origin, list)
        })
        .collect()
}

/// The near mesh of the buildings `list`, placed at `origin`.
fn near_part(
    buildings: &[Building],
    specs: &TileSpecs,
    (origin, list): &([f32; 3], Vec<u32>),
) -> HousePart {
    let mut mesh = MeshArrays::default();
    for &j in list {
        let at = Vec3::from(*origin);
        draw_building(buildings, specs, j as usize, Lod::Near, &mut mesh, at);
    }
    mesh.shrink_to_fit();
    HousePart {
        origin: *origin,
        mesh,
    }
}

/// A tile's near houses not meshed: what a phone keeps to make each chunk
/// near a camera ([`crate::lazy_houses`]); the same meshes as
/// [`HouseMeshes::near`].
pub struct NearHouses {
    buildings: Vec<Building>,
    specs: TileSpecs,
    chunks: Vec<([f32; 3], Vec<u32>)>,
}

impl NearHouses {
    /// `None` without buildings.
    pub fn new(
        buildings: Vec<Building>,
        specs: TileSpecs,
        tile_origin: [f32; 2],
        size: f32,
    ) -> Option<Self> {
        let chunks = near_chunks(&buildings, tile_origin, size);
        (!chunks.is_empty()).then_some(Self {
            buildings,
            specs,
            chunks,
        })
    }

    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Where chunk `i` is placed.
    pub fn origin(&self, i: usize) -> [f32; 3] {
        self.chunks[i].0
    }

    /// Chunk `i`, meshed now.
    pub fn part(&self, i: usize) -> HousePart {
        near_part(&self.buildings, &self.specs, &self.chunks[i])
    }
}

/// The meshes of a tile's houses: near chunks, the merged mid and far
/// meshes (see the module docs). `tile_origin` is the tile's corner,
/// `size` its side (m). A building whose parts cover it is drawn as its
/// parts; one with other parts, as itself with the parts on top.
pub fn tile_houses(
    buildings: &[Building],
    specs: &TileSpecs,
    tile_origin: [f32; 2],
    size: f32,
) -> HouseMeshes {
    let near = near_chunks(buildings, tile_origin, size)
        .iter()
        .map(|c| near_part(buildings, specs, c))
        .collect();
    HouseMeshes {
        near,
        ..mid_and_far(buildings, specs, tile_origin, size)
    }
}

/// [`tile_houses`] without the near chunks.
pub fn mid_and_far(
    buildings: &[Building],
    specs: &TileSpecs,
    tile_origin: [f32; 2],
    size: f32,
) -> HouseMeshes {
    if buildings.is_empty() {
        return HouseMeshes::default();
    }
    let centre = Vec3::new(
        tile_origin[0] + size / 2.0,
        mean_y(buildings.iter()),
        tile_origin[1] + size / 2.0,
    );
    let mut mid = MeshArrays::default();
    let mut far = MeshArrays::default();
    for (j, b) in buildings.iter().enumerate() {
        draw_building(buildings, specs, j, Lod::Mid, &mut mid, centre);
        if outline_area(&b.outline) >= FAR_MIN_AREA_M2 {
            draw_building(buildings, specs, j, Lod::Far, &mut far, centre);
        }
    }
    let part = |mut mesh: MeshArrays| {
        mesh.shrink_to_fit();
        (!mesh.indices.is_empty()).then(|| HousePart {
            origin: centre.to_array(),
            mesh,
        })
    };
    HouseMeshes {
        mid: part(mid),
        far: part(far),
        ..HouseMeshes::default()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::house_style::{HouseSpec, Surface};
    use ocw_world::buildings::{BuildingKind, BuildingTags, Roof};
    use std::collections::HashMap;

    pub(crate) fn spec(shape: RoofShape, roof_h: f32) -> HouseSpec {
        let s = Surface {
            layer: Layer::Plaster,
            colour: [0.8; 3],
        };
        HouseSpec {
            shape,
            roof_h,
            eave_y: 106.0,
            wall_bottom: 99.5,
            ground_y: 100.0,
            overhang: 0.6,
            parapet: 0.5,
            wall: s,
            upper: s,
            roof: Surface {
                layer: Layer::RoofInterlock,
                colour: [0.5, 0.2, 0.1],
            },
            window: Some(0),
            shutters: Some(ShutterKind::Louvred),
            door: DoorKind::Panelled,
            levels: 2,
            storey_h: 3.0,
            chimney: false,
            canopy: false,
            skeleton: false,
            dormers: None,
            balcony: None,
            seed: 0x5EED_1234,
            footing: Default::default(),
        }
    }

    fn building(roof: Roof) -> Building {
        Building {
            kind: BuildingKind::House,
            outline: vec![[0.0, 0.0], [12.0, 0.0], [12.0, 8.0], [0.0, 8.0]],
            holes: vec![],
            base_y: 99.5,
            eave_y: 106.0,
            roof,
            tags: BuildingTags::default(),
            parts: Default::default(),
        }
    }

    /// The drawn up-facing roof area (m2) of one flat-roofed building at
    /// near, mid and far (no parapet, no overhang).
    fn drawn_roof_area(b: &Building) -> [f64; 3] {
        let flat = HouseSpec {
            parapet: 0.0,
            overhang: 0.0,
            ..spec(RoofShape::Flat, 0.0)
        };
        let specs = TileSpecs {
            specs: vec![flat],
            parts: vec![vec![]],
            ..TileSpecs::default()
        };
        let m = tile_houses(std::slice::from_ref(b), &specs, [0.0, 0.0], 250.0);
        let up = |mesh: &MeshArrays| -> f64 {
            mesh.indices
                .chunks(3)
                .filter(|t| t.iter().all(|&i| mesh.normals[i as usize][1] > 0.5))
                .map(|t| {
                    let [a, b, c] = [0, 1, 2].map(|k| mesh.positions[t[k] as usize]);
                    f64::from(((b[0] - a[0]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[0] - a[0])).abs())
                        / 2.0
                })
                .sum()
        };
        [
            m.near.iter().map(|p| up(&p.mesh)).sum(),
            m.mid.as_ref().map_or(0.0, |p| up(&p.mesh)),
            m.far.as_ref().map_or(0.0, |p| up(&p.mesh)),
        ]
    }

    fn footprint(b: &Building) -> f64 {
        ocw_world::buildings::footprint_area(&b.outline, &b.holes)
    }

    fn assert_roof_covers(name: &str, b: &Building) {
        let want = footprint(b);
        let perimeter: f64 = std::iter::once(&b.outline)
            .chain(b.holes.iter())
            .map(|r| {
                (0..r.len())
                    .map(|i| {
                        let (p, q) = (r[i], r[(i + 1) % r.len()]);
                        f64::from(((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt())
                    })
                    .sum::<f64>()
            })
            .sum();
        let got = drawn_roof_area(b);
        // Near: the footprint itself. Mid and far sit inside it by their
        // inset (spec 4.8): the footprint minus inset x perimeter, within
        // 1.5 % of the footprint for the corners.
        assert!(
            (got[0] - want).abs() <= want * 0.001,
            "{name} near: roof {:.2} m2 of {want:.2} m2",
            got[0]
        );
        for (lod, g, inset) in [("mid", got[1], MID_INSET_M), ("far", got[2], FAR_INSET_M)] {
            let expect = want - f64::from(inset) * perimeter;
            assert!(
                (g - expect).abs() <= want * 0.015,
                "{name} {lod}: roof {g:.2} m2, expected {expect:.2} m2 of {want:.2} m2"
            );
        }
    }

    #[test]
    fn flat_roofs_of_many_points_have_no_holes_at_any_distance() {
        // Roofs with 36 points and more lost their last ears (the loop bound
        // shrank with the polygon).
        for n in [40usize, 55, 80] {
            let outline = (0..n)
                .map(|i| {
                    let a = i as f32 / n as f32 * std::f32::consts::TAU;
                    [14.0 * a.cos() + 3.0 * (3.0 * a).cos(), 9.0 * a.sin()]
                })
                .collect();
            let b = Building {
                outline,
                ..building(Roof::Flat)
            };
            assert_roof_covers(&format!("{n} points"), &b);
        }
    }

    #[test]
    fn courtyard_roofs_of_tenerife_have_no_holes_at_any_distance() {
        let v: serde_json::Value = serde_json::from_str(include_str!(
            "../../ocw-world/tests/fixtures/roof-courtyards.json"
        ))
        .expect("fixture json");
        let ring = |r: &serde_json::Value| -> Vec<[f32; 2]> {
            r.as_array()
                .expect("ring")
                .iter()
                .map(|p| {
                    [
                        p[0].as_f64().expect("x") as f32,
                        p[1].as_f64().expect("z") as f32,
                    ]
                })
                .collect()
        };
        for (name, d) in v.as_object().expect("object") {
            let b = Building {
                outline: ring(&d["outline"]),
                holes: d["holes"]
                    .as_array()
                    .expect("holes")
                    .iter()
                    .map(ring)
                    .collect(),
                ..building(Roof::Flat)
            };
            assert_roof_covers(name, &b);
        }
    }

    /// A house has one roof (realism stage TX1): the same layer and colour
    /// near, mid and far, drawn again after streaming, alone or among
    /// others.
    #[test]
    fn a_house_keeps_its_roof_at_every_distance_and_after_streaming() {
        let styles = &*crate::house_style::STYLES;
        let look = crate::house_style::HouseLook::default();
        let at = |i: usize| -> Building {
            let (x, z) = (i as f32 * 23.0, i as f32 * 5.0);
            Building {
                kind: BuildingKind::House,
                outline: vec![[x, z], [x + 12.0, z], [x + 12.0, z + 9.0], [x, z + 9.0]],
                ..building(if i.is_multiple_of(3) {
                    Roof::Flat
                } else {
                    Roof::Gabled { height_m: 3.0 }
                })
            }
        };
        let village: Vec<Building> = (0..40).map(at).collect();
        let specs = |v: &[Building], st: usize| TileSpecs {
            specs: v
                .iter()
                .map(|b| crate::house_style::resolve(b, None, styles, st, &look))
                .collect(),
            ..Default::default()
        };
        // The paint of the faces looking up: the roof.
        let roofs = |m: &MeshArrays| -> std::collections::BTreeSet<(u32, [u32; 3])> {
            (0..m.positions.len())
                .filter(|&k| m.normals[k][1] > 0.3)
                .map(|k| {
                    let c = m.colors[k];
                    let layer = decode_uv_b(m.uvs_b[k]).0;
                    (layer, [c[0], c[1], c[2]].map(f32::to_bits))
                })
                .collect()
        };
        for st in 0..styles.styles.len() {
            let all = specs(&village, st);
            for (i, b) in village.iter().enumerate() {
                // Without the near details, whose own tops look up too.
                let bare = HouseSpec {
                    parapet: 0.0,
                    chimney: false,
                    dormers: None,
                    balcony: None,
                    ..all.specs[i]
                };
                let want = std::collections::BTreeSet::from([(
                    bare.roof.layer as u32,
                    bare.roof.colour.map(f32::to_bits),
                )]);
                for lod in [Lod::Near, Lod::Mid, Lod::Far] {
                    assert_eq!(roofs(&draw(b, &bare, lod)), want, "style {st}, house {i}");
                }
                // The tile dropped and streamed in again.
                let again = specs(std::slice::from_ref(&at(i)), st);
                assert_eq!(again.specs[0], all.specs[i]);
            }
        }
    }

    /// The covering changes the picture, never the shape (TX1); a flat
    /// roof's tiles lie square to its longest wall.
    #[test]
    fn roof_materials_do_not_change_the_geometry() {
        let mut b = building(Roof::Flat);
        let (s, c) = 0.4f32.sin_cos();
        b.outline = [[0.0, 0.0], [14.0, 0.0], [14.0, 8.0], [0.0, 8.0]]
            .iter()
            .map(|p: &[f32; 2]| [300.0 + c * p[0] - s * p[1], 500.0 + s * p[0] + c * p[1]])
            .collect();
        for shape in RoofShape::ALL.iter().copied() {
            let h = spec(shape, if shape == RoofShape::Flat { 0.0 } else { 3.0 });
            for lod in [Lod::Near, Lod::Mid, Lod::Far] {
                let first = draw(&b, &h, lod);
                for layer in Layer::TEXTURED {
                    let mut h = h;
                    h.roof.layer = layer;
                    let m = draw(&b, &h, lod);
                    assert_eq!(m.positions, first.positions);
                    assert_eq!(m.normals, first.normals);
                    assert_eq!(m.indices, first.indices);
                    assert_eq!(m.uvs, first.uvs);
                }
            }
        }
        let mut h = spec(RoofShape::Flat, 0.0);
        h.parapet = 0.0;
        h.roof.layer = Layer::TerraceTiles;
        let m = draw(&b, &h, Lod::Near);
        for (uv, p) in m
            .uvs
            .iter()
            .zip(&m.normals)
            .zip(&m.uvs_b)
            .filter(|((_, n), l)| n[1] > 0.9 && decode_uv_b(**l).0 == Layer::TerraceTiles as u32)
            .zip(&m.positions)
            .map(|(((uv, _), _), p)| (uv, p))
        {
            // Every corner of the 14 x 8 m roof at a corner of its picture.
            let near = |v: f32, ends: [f32; 2]| ends.iter().any(|e| (v - e).abs() < 1e-3);
            assert!(near(uv[0], [0.0, 14.0]), "{uv:?} at {p:?}");
            assert!(near(uv[1].abs(), [0.0, 8.0]), "{uv:?} at {p:?}");
        }
    }

    fn windows() -> Vec<WindowStyle> {
        crate::house_style::STYLES.windows.clone()
    }

    fn draw(b: &Building, h: &HouseSpec, lod: Lod) -> MeshArrays {
        let mut m = MeshArrays::default();
        house_arrays(b, h, lod, &windows(), &mut m, Vec3::ZERO);
        m
    }

    /// Edges by welded position: every edge above the open bottom must be
    /// shared by exactly two triangles in opposite directions.
    fn assert_closed(m: &MeshArrays, bottom: f32) {
        let key = |p: [f32; 3]| {
            (
                (p[0] * 1000.0).round() as i64,
                (p[1] * 1000.0).round() as i64,
                (p[2] * 1000.0).round() as i64,
            )
        };
        type Point = (i64, i64, i64);
        let mut edges: HashMap<(Point, Point), i32> = HashMap::new();
        for t in m.indices.chunks(3) {
            for k in 0..3 {
                let (a, b) = (
                    key(m.positions[t[k] as usize]),
                    key(m.positions[t[(k + 1) % 3] as usize]),
                );
                if a == b {
                    continue;
                }
                *edges.entry((a, b)).or_default() += 1;
            }
        }
        let bottom = (bottom * 1000.0).round() as i64;
        for (&(a, b), &n) in &edges {
            if a.1 == bottom && b.1 == bottom {
                continue; // the open foot of the walls
            }
            let back = edges.get(&(b, a)).copied().unwrap_or(0);
            assert_eq!((n, back), (1, 1), "edge {a:?} → {b:?}");
        }
    }

    fn y_range(m: &MeshArrays) -> (f32, f32) {
        m.positions
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(p[1]), hi.max(p[1]))
            })
    }

    /// Every roof shape over a rectangle is closed with its walls (mid
    /// LOD: no overhang), reaches its height and faces outwards.
    #[test]
    fn roof_shapes_are_watertight_with_their_heights() {
        for shape in RoofShape::ALL.iter().copied() {
            let roof = if shape == RoofShape::Flat {
                Roof::Flat
            } else {
                Roof::Gabled { height_m: 3.0 }
            };
            let h = HouseSpec {
                parapet: 0.0,
                ..spec(shape, if shape == RoofShape::Flat { 0.0 } else { 3.0 })
            };
            // Mid without the inset: exactly the footprint.
            let mut m = MeshArrays::default();
            let b = building(roof);
            house_arrays(&b, &h, Lod::Near, &windows(), &mut m, Vec3::ZERO);
            let o = HouseSpec { overhang: 0.0, ..h };
            let mut closed = MeshArrays::default();
            house_arrays(&b, &o, Lod::Near, &windows(), &mut closed, Vec3::ZERO);
            assert_closed(&closed, 99.5);
            let (lo, hi) = y_range(&closed);
            assert_eq!(lo, 99.5, "{shape:?}");
            assert!(
                (hi - (106.0 + h.roof_h)).abs() < 1e-4,
                "{shape:?}: top {hi}"
            );
            // Every triangle winds towards its normal, and the normal
            // points away from the house's centre (the shapes are convex).
            let centre = Vec3::new(6.0, 103.0, 4.0);
            for tri in closed.indices.chunks(3) {
                let [a, b, c] = [0, 1, 2].map(|j| Vec3::from(closed.positions[tri[j] as usize]));
                let n = Vec3::from(closed.normals[tri[0] as usize]);
                assert!(
                    (b - a).cross(c - a).dot(n) > 0.0,
                    "{shape:?}: winding at {a}"
                );
                assert!(
                    n.dot((a + b + c) / 3.0 - centre) > 0.0,
                    "{shape:?}: inward at {a}"
                );
            }
            assert!(!m.indices.is_empty());
        }
    }

    #[test]
    fn ridges_follow_the_first_edge_and_skillions_rise_away_from_it() {
        // Ridge points of a gable: all top vertices at v = 4 (the middle of
        // the 8 m side), spanning u = 0 … 12.
        let b = building(Roof::Gabled { height_m: 3.0 });
        let h = HouseSpec {
            overhang: 0.0,
            ..spec(RoofShape::Gabled, 3.0)
        };
        let m = draw(&b, &h, Lod::Near);
        let top: Vec<[f32; 3]> = m
            .positions
            .iter()
            .copied()
            .filter(|p| (p[1] - 109.0).abs() < 1e-4)
            .collect();
        assert!(top.iter().all(|p| (p[2] - 4.0).abs() < 1e-4));
        assert!(
            top.iter().any(|p| p[0].abs() < 1e-4) && top.iter().any(|p| (p[0] - 12.0).abs() < 1e-4)
        );
        // A hipped ridge is shorter by the half width at both ends.
        let m = draw(
            &b,
            &HouseSpec {
                overhang: 0.0,
                ..spec(RoofShape::Hipped, 3.0)
            },
            Lod::Near,
        );
        let xs: Vec<f32> = m
            .positions
            .iter()
            .filter(|p| (p[1] - 109.0).abs() < 1e-4)
            .map(|p| p[0])
            .collect();
        let (lo, hi) = xs
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(*x), b.max(*x)));
        assert!(
            (lo - 4.0).abs() < 1e-4 && (hi - 8.0).abs() < 1e-4,
            "{lo} {hi}"
        );
        // A skillion: high along the far side (v = 8), low along the first edge.
        let m = draw(
            &b,
            &HouseSpec {
                overhang: 0.0,
                ..spec(RoofShape::Skillion, 2.0)
            },
            Lod::Near,
        );
        for p in m.positions.iter().filter(|p| (p[1] - 108.0).abs() < 1e-4) {
            assert!((p[2] - 8.0).abs() < 1e-4, "{p:?}");
        }
        // A pyramid: one apex above the centre.
        let m = draw(
            &b,
            &HouseSpec {
                overhang: 0.0,
                ..spec(RoofShape::Pyramidal, 4.0)
            },
            Lod::Near,
        );
        for p in m.positions.iter().filter(|p| (p[1] - 110.0).abs() < 1e-4) {
            assert!(
                (p[0] - 6.0).abs() < 1e-4 && (p[2] - 4.0).abs() < 1e-4,
                "{p:?}"
            );
        }
    }

    #[test]
    fn overhangs_extend_the_roof_along_its_pitch() {
        let b = building(Roof::Gabled { height_m: 3.0 });
        let h = spec(RoofShape::Gabled, 3.0); // overhang 0.6
        let m = draw(&b, &h, Lod::Near);
        // Roof faces (tile layer) reach 0.6 m beyond the long walls and 0.42 m
        // beyond the gables, lowered along the pitch (3 m over 4 m).
        let roof: Vec<[f32; 3]> = m
            .positions
            .iter()
            .zip(&m.uvs_b)
            .filter(|(_, b)| decode_uv_b(**b).0 == h.roof.layer as u32)
            .map(|(p, _)| *p)
            .collect();
        let zmin = roof.iter().map(|p| p[2]).fold(f32::MAX, f32::min);
        let xmax = roof.iter().map(|p| p[0]).fold(f32::MIN, f32::max);
        let ymin = roof.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        assert!((zmin + 0.6).abs() < 1e-4, "{zmin}");
        assert!((xmax - 12.42).abs() < 1e-4, "{xmax}");
        assert!((ymin - (106.0 - 0.6 * 0.75)).abs() < 1e-4, "{ymin}");
        // Mid: no overhang, walls and roof inside the near ones.
        let mid = draw(&b, &h, Lod::Mid);
        let (lo_x, hi_x) = mid
            .positions
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, c), p| (a.min(p[0]), c.max(p[0])));
        assert!((lo_x - MID_INSET_M).abs() < 1e-4 && (hi_x - (12.0 - MID_INSET_M)).abs() < 1e-4);
        assert!(mid.indices.len() < m.indices.len());
    }

    #[test]
    fn walls_carry_windows_storeys_and_one_door() {
        let b = building(Roof::Gabled { height_m: 3.0 });
        let h = spec(RoofShape::Gabled, 3.0);
        let m = draw(&b, &h, Lod::Mid);
        let ws = &windows()[0];
        let mut doors = std::collections::BTreeSet::new();
        for (uvb, c) in m.uvs_b.iter().zip(&m.colors) {
            let (lo, up, w, storey, levels) = decode_uv_b(*uvb);
            if w > 0 {
                assert_eq!((lo, up), (Layer::Plaster as u32, Layer::Plaster as u32));
                assert_eq!(w, 1);
                assert!((storey - 3.0).abs() < 1e-4);
                assert_eq!(levels, 2);
            }
            let (door, _) = decode_alpha(c[3]);
            if door > 0 {
                doors.insert(door);
            }
        }
        assert_eq!(doors.len(), 1, "one door: {doors:?}");
        // The long wall (11.7 m) gets round(11.7 / 3.4) = 3 bays; the door is one of them.
        assert!(*doors.iter().next().unwrap() <= 3);
        let (n, s) = bays(11.7, ws.bay_m);
        assert_eq!(n, 3);
        assert!((n as f32 * ws.bay_m / 11.7 - s).abs() < 1e-6);
        assert_eq!(bays(1.0, 3.4), (0, 1.0));
        // Far: no windows, no doors.
        let far = draw(&b, &h, Lod::Far);
        assert!(far.uvs_b.iter().all(|u| decode_uv_b(*u).2 == 0));
        assert!(far.colors.iter().all(|c| c[3] == 0.0));
        // Encoding round trip.
        let p = Paint {
            lower: Layer::Plaster,
            upper: Layer::Timber,
            colour: [0.5; 3],
            window: 3,
            storey_dm: 28,
            levels: 4,
            door: 2,
            light_seed: 4095,
            shutters: Some(ShutterKind::Heart),
            door_kind: DoorKind::Tall,
        };
        assert_eq!(decode_uv_b(p.uv_b()), (1, 2, 3, 2.8, 4));
        assert_eq!(decode_joinery(p.uv_b()), (4, 5));
        // The bits of a bridge (`structure.wesl`) stay clear of them.
        assert_eq!(p.uv_b()[0] as u32 & (7 * 256), 0);
        assert_eq!(decode_joinery(Paint { window: 0, ..p }.uv_b()), (0, 0));
        assert_eq!(decode_alpha(p.rgba()[3]), (2, 4095));
        // Walls without windows carry no seed (the far LOD: alpha 0).
        let plain = Paint { window: 0, ..p };
        assert_eq!(decode_alpha(plain.rgba()[3]), (2, 0));
        // One kind of shutters and door on the whole house, near and mid.
        for lod in [Lod::Near, Lod::Mid] {
            for u in &draw(&b, &h, lod).uvs_b {
                let (_, _, w, ..) = decode_uv_b(*u);
                if w > 0 && w != ROOF_DETAIL {
                    assert_eq!(decode_joinery(*u), (1, 1));
                }
            }
        }
        // A wall with windows stands upright, its u runs along
        // cross(normal, up) and its v up: `building.wesl` lays the relief of
        // shutters and doors by that (slats were lit from below).
        for t in m.indices.chunks(3) {
            let [i, j, k] = [t[0], t[1], t[2]].map(|i| i as usize);
            let (_, _, w, ..) = decode_uv_b(m.uvs_b[i]);
            if w == 0 || w == ROOF_DETAIL {
                continue;
            }
            let normal = Vec3::from(m.normals[i]);
            let along = normal.cross(Vec3::Y);
            assert!((along.length() - 1.0).abs() < 1e-4, "{normal}");
            for (a, b) in [(i, j), (j, k), (k, i)] {
                let d = Vec3::from(m.positions[b]) - Vec3::from(m.positions[a]);
                let (u, v) = (m.uvs[b][0] - m.uvs[a][0], m.uvs[b][1] - m.uvs[a][1]);
                assert!(u * d.dot(along) >= -1e-4 && (v - d.y).abs() < 1e-3);
                assert!((u.abs() - d.dot(along).abs()).abs() < 0.25 * u.abs() + 1e-3);
            }
        }
        // Every wall of one building has the same seed, buildings differ.
        let seeds: std::collections::BTreeSet<u32> = m
            .uvs_b
            .iter()
            .zip(&m.colors)
            .filter(|(u, _)| decode_uv_b(**u).2 > 0)
            .map(|(_, c)| decode_alpha(c[3]).1)
            .collect();
        assert_eq!(seeds.len(), 1, "{seeds:?}");
        let mut other = b.clone();
        other.outline.iter_mut().for_each(|p| p[0] += 37.0);
        let m2 = draw(
            &other,
            &HouseSpec {
                seed: crate::house_style::seed_of(&other),
                ..h
            },
            Lod::Near,
        );
        let seed2 = m2
            .uvs_b
            .iter()
            .zip(&m2.colors)
            .find(|(u, _)| decode_uv_b(**u).2 > 0)
            .map(|(_, c)| decode_alpha(c[3]).1)
            .unwrap();
        assert_ne!(Some(&seed2), seeds.iter().next());
    }

    #[test]
    fn flat_roofs_parapets_courtyards_and_canopies() {
        let mut b = building(Roof::Flat);
        b.outline = vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]];
        b.holes = vec![vec![[8.0, 8.0], [8.0, 12.0], [12.0, 12.0], [12.0, 8.0]]];
        let h = spec(RoofShape::Flat, 0.0);
        let m = draw(&b, &h, Lod::Near);
        let (_, hi) = y_range(&m);
        assert!((hi - 106.5).abs() < 1e-4, "parapet top {hi}");
        // Without the parapet the roof closes the walls, courtyard included.
        let m = draw(&b, &HouseSpec { parapet: 0.0, ..h }, Lod::Near);
        assert_closed(&m, 99.5);
        // Mid: no parapet, roof a little lower (inside the near one).
        let mid = draw(&b, &h, Lod::Mid);
        let (_, hi) = y_range(&mid);
        assert!(hi < 106.0 && hi > 105.8, "{hi}");
        // A canopy: a slab with posts, no walls down to the ground.
        let c = HouseSpec {
            canopy: true,
            wall_bottom: 105.65,
            window: None,
            parapet: 0.0,
            ..h
        };
        let m = draw(&building(Roof::Flat), &c, Lod::Near);
        let low = m.positions.iter().filter(|p| p[1] < 100.0).count();
        assert_eq!(low, 4 * 4 * 2, "four posts reach the ground");
        let mid = draw(&building(Roof::Flat), &c, Lod::Mid);
        assert!(mid.positions.iter().all(|p| p[1] > 105.0));
    }

    #[test]
    fn insets_shrink_rings_and_courtyards() {
        let sq = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        assert_eq!(
            inset_ring(&sq, 1.0),
            vec![[1.0, 1.0], [9.0, 1.0], [9.0, 9.0], [1.0, 9.0]]
        );
        // A clockwise hole grows (into the building).
        let hole = [[4.0, 4.0], [4.0, 6.0], [6.0, 6.0], [6.0, 4.0]];
        assert_eq!(
            inset_ring(&hole, 1.0),
            vec![[3.0, 3.0], [3.0, 7.0], [7.0, 7.0], [7.0, 3.0]]
        );
        assert_eq!(inset_ring(&sq, -0.5)[0], [-0.5, -0.5]);
        assert_eq!(
            door_wall(&[[0.0, 0.0], [12.0, 0.0], [12.0, 8.0], [0.0, 8.0]]),
            Some(0)
        );
        assert_eq!(door_wall(&[[0.0, 0.0], [2.0, 0.0], [2.0, 2.0]]), None);
    }

    #[test]
    fn pyramids_on_polygons_and_chimneys() {
        let ring: Vec<[f32; 2]> = (0..8)
            .map(|i| {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                [3.0 * a.cos(), 3.0 * a.sin()]
            })
            .collect();
        let tower = Building {
            outline: ring.clone(),
            roof: Roof::Flat,
            ..building(Roof::Flat)
        };
        let h = HouseSpec {
            overhang: 0.0,
            ..spec(RoofShape::Pyramidal, 10.0)
        };
        let m = draw(&tower, &h, Lod::Mid);
        let (_, hi) = y_range(&m);
        assert!((hi - 116.0).abs() < 1e-4);
        let near = draw(&tower, &HouseSpec { overhang: 0.0, ..h }, Lod::Near);
        assert_closed(&near, 99.5);
        // A chimney rises 0.9 m above the ridge.
        let b = building(Roof::Gabled { height_m: 3.0 });
        let h = HouseSpec {
            chimney: true,
            ..spec(RoofShape::Gabled, 3.0)
        };
        let (_, hi) = y_range(&draw(&b, &h, Lod::Near));
        assert!((hi - 109.9).abs() < 1e-4, "{hi}");
        let (_, hi) = y_range(&draw(&b, &h, Lod::Mid));
        assert!(hi < 109.0 + 1e-3, "no chimney in mid: {hi}");
    }

    // --- v3.26: roofs over polygons, dormers, balconies, parts --------------

    fn polygon(outline: Vec<[f32; 2]>, holes: Vec<Vec<[f32; 2]>>) -> Building {
        Building {
            outline,
            holes,
            roof: Roof::Flat,
            tags: BuildingTags {
                skeleton_roof_m: Some(3.2),
                ..Default::default()
            },
            ..building(Roof::Flat)
        }
    }

    fn l_house() -> Building {
        polygon(
            vec![
                [0.0, 0.0],
                [20.0, 0.0],
                [20.0, 8.0],
                [8.0, 8.0],
                [8.0, 20.0],
                [0.0, 20.0],
            ],
            vec![],
        )
    }

    fn skeleton_spec(shape: RoofShape, roof_h: f32) -> HouseSpec {
        HouseSpec {
            skeleton: true,
            overhang: 0.0,
            ..spec(shape, roof_h)
        }
    }

    /// The signed volume of a mesh open only at its foot (`bottom`): with
    /// the origin on the foot's plane the missing bottom adds nothing.
    fn volume(m: &MeshArrays, bottom: f32) -> f32 {
        m.indices
            .chunks(3)
            .map(|t| {
                let [a, b, c] = [0, 1, 2].map(|j| {
                    let p = m.positions[t[j] as usize];
                    Vec3::new(p[0], p[1] - bottom, p[2])
                });
                a.dot(b.cross(c)) / 6.0
            })
            .sum()
    }

    /// The highest point of the mesh above (x, z).
    fn top_at(m: &MeshArrays, x: f32, z: f32) -> Option<f32> {
        let mut best: Option<f32> = None;
        for t in m.indices.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|j| Vec3::from(m.positions[t[j] as usize]));
            let d = (b.x - a.x) * (c.z - a.z) - (c.x - a.x) * (b.z - a.z);
            if d.abs() < 1e-9 {
                continue;
            }
            let u = ((x - a.x) * (c.z - a.z) - (c.x - a.x) * (z - a.z)) / d;
            let v = ((b.x - a.x) * (z - a.z) - (x - a.x) * (b.z - a.z)) / d;
            if u < -1e-5 || v < -1e-5 || u + v > 1.0 + 1e-5 {
                continue;
            }
            let y = a.y + u * (b.y - a.y) + v * (c.y - a.y);
            best = Some(best.map_or(y, |q| q.max(y)));
        }
        best
    }

    /// Hipped and gabled roofs over L-, T- and U-shaped, odd and courtyard
    /// footprints are closed with their walls, face outwards (a positive
    /// volume of walls plus roof), reach their height with the ridges in
    /// the arms' middles, and a gabled one has its gables on the walls.
    #[test]
    fn skeleton_roofs_are_watertight_with_their_heights_and_ridges() {
        let t_shape = vec![
            [0.0, 0.0],
            [24.0, 0.0],
            [24.0, 8.0],
            [16.0, 8.0],
            [16.0, 18.0],
            [8.0, 18.0],
            [8.0, 8.0],
            [0.0, 8.0],
        ];
        let u_shape = vec![
            [0.0, 0.0],
            [18.0, 0.0],
            [18.0, 16.0],
            [12.0, 16.0],
            [12.0, 6.0],
            [6.0, 6.0],
            [6.0, 16.0],
            [0.0, 16.0],
        ];
        let odd = vec![
            [0.0, 0.0],
            [14.0, 1.0],
            [17.0, 7.0],
            [11.0, 9.0],
            [12.0, 15.0],
            [2.0, 13.0],
        ];
        let court = (
            vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            vec![vec![[6.0, 6.0], [6.0, 14.0], [14.0, 14.0], [14.0, 6.0]]],
        );
        let shapes = [
            l_house(),
            polygon(t_shape, vec![]),
            polygon(u_shape, vec![]),
            polygon(odd, vec![]),
            polygon(court.0, court.1),
        ];
        for (i, b) in shapes.iter().enumerate() {
            let area =
                outline_area(&b.outline) - b.holes.iter().map(|h| outline_area(h)).sum::<f32>();
            for shape in [RoofShape::Hipped, RoofShape::Gabled] {
                let h = skeleton_spec(shape, 3.2);
                let m = draw(b, &h, Lod::Near);
                assert_closed(&m, 99.5);
                let walls = area * (106.0 - 99.5);
                let v = volume(&m, 99.5);
                assert!(
                    v > walls && v < walls + area * 3.2,
                    "{i} {shape:?}: {v} vs {walls}"
                );
                let (lo, hi) = y_range(&m);
                assert_eq!(lo, 99.5);
                assert!(
                    hi > 106.0 + 1.0 && hi < 106.0 + 3.2 * 1.5,
                    "{i} {shape:?}: {hi}"
                );
            }
        }
        // The L (8 m arms): hipped to 3.2 m at (4, 4), (16, 4), (4, 16).
        let m = draw(
            &l_house(),
            &skeleton_spec(RoofShape::Hipped, 3.2),
            Lod::Near,
        );
        for (x, z) in [
            (4.0, 4.0),
            (16.0, 4.0),
            (4.0, 16.0),
            (10.0, 4.0),
            (4.0, 10.0),
        ] {
            let y = top_at(&m, x, z).unwrap();
            assert!((y - 109.2).abs() < 1e-3, "({x}, {z}): {y}");
        }
        assert!((top_at(&m, 19.0, 4.0).unwrap() - (106.0 + 0.8)).abs() < 1e-3);
        // Gabled: the ridges run out to the arm ends' walls.
        let m = draw(
            &l_house(),
            &skeleton_spec(RoofShape::Gabled, 3.2),
            Lod::Near,
        );
        assert!((top_at(&m, 19.99, 4.0).unwrap() - 109.2).abs() < 1e-2);
        assert!((top_at(&m, 4.0, 19.99).unwrap() - 109.2).abs() < 1e-2);
        // The gables are walls: vertical faces with the upper floors' paint.
        let gable_tris = m
            .normals
            .iter()
            .zip(&m.positions)
            .filter(|(n, p)| n[1].abs() < 1e-6 && p[1] > 106.5)
            .count();
        assert!(gable_tris >= 2);
    }

    /// The overhanging near roof and the mid and far roofs inside it.
    #[test]
    fn skeleton_roofs_nest_their_levels_of_detail() {
        let b = l_house();
        let h = HouseSpec {
            overhang: 0.6,
            ..skeleton_spec(RoofShape::Hipped, 3.2)
        };
        let near = draw(&b, &h, Lod::Near);
        let mid = draw(&b, &h, Lod::Mid);
        let far = draw(&b, &h, Lod::Far);
        let mut k = 0;
        for x in (1..20).map(|v| v as f32 - 0.25) {
            for z in (1..20).map(|v| v as f32 - 0.25) {
                let (Some(n), Some(m)) = (top_at(&near, x, z), top_at(&mid, x, z)) else {
                    continue;
                };
                assert!(m < n, "mid above near at ({x}, {z}): {m} {n}");
                if let Some(f) = top_at(&far, x, z) {
                    assert!(f < m, "far above mid at ({x}, {z})");
                }
                k += 1;
            }
        }
        assert!(k > 150, "{k}");
        // The near roof overhangs the walls (eaves lowered along the pitch).
        let (lo_x, _) = near
            .positions
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, c), p| (a.min(p[0]), c.max(p[0])));
        assert!((lo_x + 0.6).abs() < 1e-3, "{lo_x}");
        let (lo_x, _) = mid
            .positions
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, c), p| (a.min(p[0]), c.max(p[0])));
        assert!((lo_x - MID_INSET_M).abs() < 1e-4);
        // A chimney rises above the ridge in the near level only.
        let c = HouseSpec { chimney: true, ..h };
        assert!(y_range(&draw(&b, &c, Lod::Near)).1 > 109.2 + 0.5);
        assert!(y_range(&draw(&b, &c, Lod::Mid)).1 < 109.2);
    }

    /// Footprints without a skeleton (self-intersecting, too many points)
    /// get a flat roof at the eaves.
    #[test]
    fn skeleton_roofs_fall_back_to_flat() {
        let bow = polygon(
            vec![[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]],
            vec![],
        );
        let many = polygon(
            (0..80)
                .map(|i| {
                    let a = i as f32 / 80.0 * std::f32::consts::TAU;
                    let r = if i % 2 == 0 { 10.0 } else { 9.0 };
                    [r * a.cos(), r * a.sin()]
                })
                .collect(),
            vec![],
        );
        for b in [bow, many] {
            for lod in [Lod::Near, Lod::Mid] {
                let m = draw(&b, &skeleton_spec(RoofShape::Gabled, 3.2), lod);
                assert!(!m.indices.is_empty());
                assert!(y_range(&m).1 <= 106.0 + 1e-4, "{lod:?}");
            }
        }
    }

    fn dormer_house(kind: Dormer, roof_h: f32) -> (Building, HouseSpec) {
        let b = building(Roof::Gabled { height_m: roof_h });
        let h = HouseSpec {
            dormers: Some(kind),
            ..spec(RoofShape::Gabled, roof_h)
        };
        (b, h)
    }

    /// Dormers (spec §14 Phase 8 T4, v3.26): planned on the long sides
    /// where the roof has room, geometry with a window near, the shader's
    /// roof detail (code 15) mid, nothing far.
    #[test]
    fn dormers_sit_on_the_long_sides_where_they_fit() {
        let (b, h) = dormer_house(Dormer::Gabled, 4.5);
        let rows = rect_rows(&b.outline, &h, Dormer::Gabled);
        assert_eq!(rows.len(), 2, "{rows:?}");
        for (_, r) in &rows {
            assert_eq!((r.count, r.spacing_dm, r.up_dm), (3, 34, 18));
            assert!((r.front - 1.2).abs() < 0.01);
            // The cells lie on the 12 m eave, centred.
            let (c0, c2) = (r.centre(0), r.centre(2));
            assert!((c0.distance(c2) - 6.8).abs() < 1e-4);
            assert!((c0.y - 106.0).abs() < 1e-5);
        }
        // Near: three dormers a side with a window each, closed solids.
        let near = draw(&b, &h, Lod::Near);
        let plain = draw(&b, &HouseSpec { dormers: None, ..h }, Lod::Near);
        assert!(near.indices.len() > plain.indices.len());
        let windows_up: Vec<f32> = near
            .positions
            .iter()
            .zip(&near.uvs_b)
            .filter(|(p, u)| decode_uv_b(**u).2 > 0 && p[1] > 107.0)
            .map(|(p, _)| p[0])
            .collect();
        assert!(!windows_up.is_empty());
        assert!(
            plain
                .positions
                .iter()
                .zip(&plain.uvs_b)
                .all(|(p, u)| decode_uv_b(*u).2 == 0 || p[1] <= 106.0 + 1e-4)
        );
        // Mid: the roof faces carry the detail.
        let mid = draw(&b, &h, Lod::Mid);
        let codes: std::collections::BTreeSet<(u32, u32)> = mid
            .uvs_b
            .iter()
            .map(|u| decode_uv_b(*u))
            .filter(|d| d.2 == ROOF_DETAIL)
            .map(|d| (d.4, (d.3 * 10.0).round() as u32))
            .collect();
        assert_eq!(codes.len(), 1, "{codes:?}");
        let (levels, up) = *codes.iter().next().unwrap();
        assert_eq!(up, 18);
        assert_eq!(
            (levels % 4, (levels / 4) % 16, levels / 64),
            (dormer_code(Dormer::Gabled), 3, 34)
        );
        assert!(
            draw(&b, &h, Lod::Far)
                .uvs_b
                .iter()
                .all(|u| decode_uv_b(*u).2 != ROOF_DETAIL)
        );
        // Shed dormers and roof windows; a low roof has no room.
        let (b, h) = dormer_house(Dormer::Shed, 4.5);
        assert!(!rect_rows(&b.outline, &h, Dormer::Shed).is_empty());
        let (b, h) = dormer_house(Dormer::Window, 3.0);
        let rows = rect_rows(&b.outline, &h, Dormer::Window);
        assert!(!rows.is_empty());
        let near = draw(&b, &h, Lod::Near);
        assert!(
            near.uvs_b
                .iter()
                .any(|u| decode_uv_b(*u).0 == Layer::Glass as u32)
        );
        let (b, h) = dormer_house(Dormer::Gabled, 1.2);
        assert!(rect_rows(&b.outline, &h, Dormer::Gabled).is_empty());
        // Skeleton roofs: on the L's long faces.
        let sk = roof_skeleton(&l_house().outline, &[], true).unwrap().0;
        let rows = skeleton_rows(&sk, 106.0, 4.5 / 4.0, Dormer::Gabled);
        assert!(rows.len() >= 2, "{rows:?}");
        assert!(rows.iter().all(|(e, _)| !sk.gable[*e]));
        let l = HouseSpec {
            dormers: Some(Dormer::Gabled),
            ..skeleton_spec(RoofShape::Gabled, 4.5)
        };
        let mid = draw(&l_house(), &l, Lod::Mid);
        assert!(mid.uvs_b.iter().any(|u| decode_uv_b(*u).2 == ROOF_DETAIL));
    }

    #[test]
    fn plan_row_follows_the_face() {
        // A hip face (trapezoid): narrower up the slope.
        let trap = [[0.0, 0.0], [16.0, 0.0], [12.0, 4.0], [4.0, 4.0]];
        let (start, front, _, n, sp) = plan_row(&trap, 1.0, Dormer::Window).unwrap();
        let cells = n as f32 * sp as f32 / 10.0;
        assert!(start >= front + 0.4 - 1e-4 && start + cells <= 16.0 - front - 0.4 + 1e-4);
        assert!(plan_row(&trap, 0.2, Dormer::Window).is_none(), "too flat");
        assert!(plan_row(&[[0.0, 0.0], [3.0, 0.0], [1.5, 1.5]], 1.0, Dormer::Gabled).is_none());
        assert_eq!(section(&trap, 2.0), vec![(2.0, 14.0)]);
    }

    /// Balconies (v3.26): along the chosen wall on the upper floors, near
    /// only; the gable end facing south the most, the long side the south one.
    #[test]
    fn balconies_run_along_their_wall_near_only() {
        let b = building(Roof::Gabled { height_m: 3.0 });
        let h = HouseSpec {
            balcony: Some(BalconySide::Long),
            ..spec(RoofShape::Gabled, 3.0)
        };
        let near = draw(&b, &h, Lod::Near);
        let out: Vec<&[f32; 3]> = near.positions.iter().filter(|p| p[2] > 8.7).collect();
        assert!(!out.is_empty(), "the balcony in front of the south wall");
        assert!(out.iter().all(|p| p[2] <= 8.0 + BALCONY_DEPTH_M + 1e-4));
        let ys: Vec<f32> = out.iter().map(|p| p[1]).collect();
        let lo = ys.iter().copied().fold(f32::MAX, f32::min);
        let hi = ys.iter().copied().fold(f32::MIN, f32::max);
        // Floor of the first storey at 103 (ground 100, 3 m storeys).
        assert!(
            (lo - (103.0 - 0.14)).abs() < 1e-4 && (hi - 104.0).abs() < 1e-4,
            "{lo} {hi}"
        );
        assert!(draw(&b, &h, Lod::Mid).positions.iter().all(|p| p[2] <= 8.0));
        // A gable balcony: off one of the gable walls (x = 0 or 12).
        let g = HouseSpec {
            balcony: Some(BalconySide::Gable),
            ..h
        };
        let near = draw(&b, &g, Lod::Near);
        assert!(near.positions.iter().any(|p| p[0] > 12.5 || p[0] < -0.5));
        assert_eq!(
            balcony_wall(&b.outline, BalconySide::Long, &[1, 3]),
            Some(2)
        );
        assert!(matches!(
            balcony_wall(&b.outline, BalconySide::Gable, &[1, 3]),
            Some(1 | 3)
        ));
        // One storey: no balcony.
        let low = HouseSpec {
            levels: 1,
            storey_h: 6.0,
            ..h
        };
        let one = draw(&b, &low, Lod::Near);
        assert!(one.positions.iter().all(|p| p[2] <= 8.0 + 0.7));
    }

    /// `building:part` (v3.26): parts covering their building are drawn
    /// instead of it, each with its own height and roof; parts that do
    /// not cover it stand on top of it, a little inside.
    #[test]
    fn parts_replace_the_outline_they_cover() {
        use ocw_world::buildings::BuildingParts;
        let outline = Building {
            outline: vec![[0.0, 0.0], [30.0, 0.0], [30.0, 12.0], [0.0, 12.0]],
            roof: Roof::Flat,
            eave_y: 112.0,
            ..building(Roof::Flat)
        };
        let nave = Building {
            outline: vec![[6.0, 0.0], [30.0, 0.0], [30.0, 12.0], [6.0, 12.0]],
            eave_y: 110.0,
            ..outline.clone()
        };
        let tower = Building {
            outline: vec![[0.0, 3.0], [6.0, 3.0], [6.0, 9.0], [0.0, 9.0]],
            roof: Roof::Gabled { height_m: 10.0 },
            eave_y: 125.0,
            ..outline.clone()
        };
        let church = Building {
            parts: BuildingParts {
                list: vec![nave, tower],
                cover: true,
            },
            ..outline.clone()
        };
        let flat = HouseSpec {
            eave_y: 112.0,
            parapet: 0.0,
            ..spec(RoofShape::Flat, 0.0)
        };
        let specs = TileSpecs {
            specs: vec![flat],
            parts: vec![vec![
                HouseSpec {
                    eave_y: 110.0,
                    ..flat
                },
                HouseSpec {
                    eave_y: 125.0,
                    overhang: 0.0,
                    ..spec(RoofShape::Pyramidal, 10.0)
                },
            ]],
            ..Default::default()
        };
        assert_eq!(specs.top(0), 135.0);
        let m = tile_houses(std::slice::from_ref(&church), &specs, [0.0, 0.0], 250.0);
        let near = &m.near[0];
        let ys: Vec<f32> = near
            .mesh
            .positions
            .iter()
            .map(|p| p[1] + near.origin[1])
            .collect();
        assert!(ys.iter().any(|y| (y - 135.0).abs() < 1e-3), "the spire");
        assert!(!ys.iter().any(|y| (y - 112.0).abs() < 1e-3), "no outline");
        // Not covered: the outline and the parts, inside it.
        let open = Building {
            parts: BuildingParts {
                cover: false,
                ..church.parts.clone()
            },
            ..church.clone()
        };
        let m = tile_houses(std::slice::from_ref(&open), &specs, [0.0, 0.0], 250.0);
        let near = &m.near[0];
        let pts: Vec<Vec3> = near
            .mesh
            .positions
            .iter()
            .map(|p| Vec3::from(*p) + Vec3::from(near.origin))
            .collect();
        assert!(pts.iter().any(|p| (p.y - 112.0).abs() < 1e-3));
        let tower_lo_x = pts
            .iter()
            .filter(|p| p.y > 113.0)
            .map(|p| p.x)
            .fold(f32::MAX, f32::min);
        assert!((tower_lo_x - PART_INSET_M).abs() < 1e-3, "{tower_lo_x}");
        // The far level keeps the spire (by the building's size).
        let far = m.far.as_ref().unwrap();
        assert!(
            far.mesh
                .positions
                .iter()
                .any(|p| p[1] + far.origin[1] > 130.0)
        );
    }

    // --- Buildings on slopes (spec 4.8.11) --------------------------------

    use crate::house_site::{Site, SiteSource, count_buried};

    /// Ground falling `grade` towards +z from 100 m at z = 0.
    fn slope(grade: f32) -> impl Fn(f32, f32) -> Option<f32> {
        move |_x, z| Some(100.0 - grade * z)
    }

    /// A road along z = `z` (its surface 3 m to each side).
    fn road_at(z: f32) -> impl Fn([f32; 2]) -> Option<([f32; 2], f32)> {
        move |p| {
            let d = (p[1] - z).abs();
            (d < crate::house_site::ROAD_REACH_M + 3.0).then_some(([p[0], z], d - 3.0))
        }
    }

    /// A house 12 × `depth` m on the ground as the world builder places it.
    fn hillside_house(x0: f32, depth: f32, ground: &dyn Fn(f32, f32) -> Option<f32>) -> Building {
        let outline = vec![[x0, 0.0], [x0 + 12.0, 0.0], [x0 + 12.0, depth], [x0, depth]];
        let hs: Vec<f32> = outline
            .iter()
            .map(|p| ground(p[0], p[1]).unwrap())
            .collect();
        let (lo, hi) = hs
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), h| (a.min(*h), b.max(*h)));
        let mean = (lo + hi) / 2.0;
        Building {
            kind: BuildingKind::House,
            outline,
            holes: vec![],
            base_y: lo - 0.5,
            eave_y: (mean + 6.0).max(hi + 2.0),
            roof: Roof::Gabled { height_m: 4.0 },
            tags: BuildingTags::default(),
            parts: Default::default(),
        }
    }

    fn style_id(id: &str) -> usize {
        crate::house_style::STYLES
            .styles
            .iter()
            .position(|s| s.id == id)
            .unwrap()
    }

    fn sited(b: &Building, site: &Site, style: usize) -> HouseSpec {
        crate::house_style::resolve_sited(
            b,
            crate::house_style::seed_of(b),
            None,
            &crate::house_style::STYLES,
            style,
            &crate::house_style::HouseLook::default(),
            Some(site),
            None,
        )
    }

    /// Every window and door the mesh shows (a façade face covering the
    /// opening's middle): (kind, its bottom, the ground in front of it).
    fn shown_openings(
        m: &MeshArrays,
        ground: &dyn Fn(f32, f32) -> Option<f32>,
    ) -> Vec<(&'static str, f32, f32)> {
        shown_places(m)
            .iter()
            .map(|o| {
                let f = o.at + o.normal * crate::house_site::FRONT_M;
                (o.kind, o.at.y, ground(f.x, f.z).unwrap())
            })
            .collect()
    }

    /// A window or door the mesh shows: the middle of its lower edge, and
    /// its width, a window's with its shutters (as `building.wesl` paints
    /// them: half a window's width on each side).
    #[derive(Debug)]
    struct Shown {
        kind: &'static str,
        at: Vec3,
        normal: Vec3,
        width: f32,
    }

    fn shown_places(m: &MeshArrays) -> Vec<Shown> {
        let windows = windows();
        let mut out = Vec::new();
        for t in m.indices.chunks(3) {
            let ix = [t[0] as usize, t[1] as usize, t[2] as usize];
            let (_, _, win, storey_h, levels) = decode_uv_b(m.uvs_b[ix[0]]);
            if win == 0 || win == 15 || m.normals[ix[0]][1].abs() > 0.1 {
                continue;
            }
            let s = &windows[win as usize - 1];
            let (door, _) = decode_alpha(m.colors[ix[0]][3]);
            let uv = ix.map(|i| Vec2::from(m.uvs[i]));
            let pos = ix.map(|i| Vec3::from(m.positions[i]));
            let n = Vec3::from(m.normals[ix[0]]);
            let lo = uv[0].min(uv[1]).min(uv[2]);
            let hi = uv[0].max(uv[1]).max(uv[2]);
            let first = (lo.x / s.bay_m).floor().max(0.0) as i32;
            let last = (hi.x / s.bay_m).ceil() as i32;
            for cell in first..last {
                for storey in 0..levels as i32 {
                    let is_door = storey == 0 && door > 0 && cell + 1 == door as i32;
                    let (bottom, top) = if is_door {
                        (0.0, s.door_height_m)
                    } else {
                        (
                            storey as f32 * storey_h + s.sill_m,
                            storey as f32 * storey_h + s.sill_m + s.height_m,
                        )
                    };
                    let c = Vec2::new((cell as f32 + 0.5) * s.bay_m, (bottom + top) / 2.0);
                    // Barycentric in the face's (u, v).
                    let (a, b, cc) = (uv[0], uv[1], uv[2]);
                    let d = (b - a).perp_dot(cc - a);
                    if d.abs() < 1e-9 {
                        continue;
                    }
                    let l1 = (c - a).perp_dot(cc - a) / d;
                    let l2 = (b - a).perp_dot(c - a) / d;
                    if l1 < -1e-4 || l2 < -1e-4 || l1 + l2 > 1.0 + 1e-4 {
                        continue;
                    }
                    let p = pos[0] + (pos[1] - pos[0]) * l1 + (pos[2] - pos[0]) * l2;
                    // Metres along the wall per metre of u.
                    let (i, j) = if (uv[1].x - uv[0].x).abs() > 1e-3 {
                        (0, 1)
                    } else {
                        (0, 2)
                    };
                    let run = (pos[j] - pos[i]).with_y(0.0).length();
                    let k = run / (uv[j].x - uv[i].x).abs();
                    let w = match (is_door, s.shutters.is_some()) {
                        (true, _) => s.door_width_m,
                        (_, true) => 2.0 * s.width_m,
                        _ => s.width_m,
                    };
                    out.push(Shown {
                        kind: if is_door { "door" } else { "window" },
                        at: p.with_y(p.y - (top - bottom) / 2.0),
                        normal: n,
                        width: w * k,
                    });
                }
            }
        }
        out
    }

    /// Spec 4.8.11 (a), (c), (d): on a slope the ground floor starts at the
    /// ground in front of the door on the wall facing the road, the storeys
    /// count from it with the base below, and no window or door the mesh
    /// shows lies under the ground – uphill road or downhill road; drawn as
    /// before, the same house has buried windows.
    #[test]
    fn a_house_on_a_slope_stands_on_its_entrance_side_with_nothing_buried() {
        let ground = slope(0.25);
        for (road_z, entrance_wall) in [(-8.0, 0usize), (20.0, 2usize)] {
            let road = road_at(road_z);
            let src = SiteSource {
                ground: &ground,
                road: &road,
            };
            let b = hillside_house(0.0, 12.0, &ground);
            let site = Site::measure(&b.outline, &b.holes, &src).unwrap();
            assert_eq!(site.road_wall().map(|w| w.0), Some(entrance_wall));
            let h = sited(&b, &site, 0);
            let door = h.footing.door.expect("a door");
            assert_eq!(usize::from(door.wall), entrance_wall);
            // The floor: the ground in front of the door (plus a plinth).
            let g = site.wall(0, entrance_wall).unwrap();
            let entrance_ground = g.span(0.0, g.len).unwrap();
            let floor = h.ground_y - h.footing.raise;
            assert!(
                floor >= entrance_ground.0 - 0.01 && floor <= entrance_ground.1 + 0.01,
                "floor {floor} vs {entrance_ground:?}"
            );
            // Q2 (a): the storeys keep their height above the floor.
            assert!(h.eave_y - h.ground_y >= 6.0 - 0.01, "{h:?}");
            assert!(h.eave_y >= site.high + 2.0 - 1e-3);
            assert!(h.footing.base.is_some());
            let mut m = MeshArrays::default();
            house_arrays_sited(
                &b,
                &h,
                Some(&site),
                Lod::Near,
                &windows(),
                &mut m,
                Vec3::ZERO,
            );
            let shown = shown_openings(&m, &ground);
            assert!(shown.iter().any(|o| o.0 == "door"), "{shown:?}");
            assert!(shown.iter().filter(|o| o.0 == "window").count() >= 4);
            for (kind, bottom, g) in &shown {
                assert!(
                    *bottom >= g - crate::house_site::BURIED_M,
                    "{kind} at {bottom} under the ground {g} (road z {road_z})"
                );
                if *kind == "window" {
                    assert!(*bottom >= g + crate::house_site::SILL_CLEAR_M - 0.15);
                }
            }
            let c = count_buried(&b.outline, &b.holes, &h, &windows(), Some(&site), &ground);
            assert_eq!((c.window_buried, c.door_buried), (0, 0), "{c:?}");
            // With the road uphill, the base shows downhill below the
            // ground floor.
            let base = h.footing.base.unwrap().surface.colour;
            let base_low = m
                .colors
                .iter()
                .zip(&m.positions)
                .any(|(c, p)| c[..3] == base[..] && p[1] < h.ground_y - 1.0);
            assert_eq!(base_low, entrance_wall == 0);
            // Drawn as before 4.8.11, the uphill windows are in the ground.
            let old = crate::house_style::resolve(
                &b,
                None,
                &crate::house_style::STYLES,
                0,
                &crate::house_style::HouseLook::default(),
            );
            let c = count_buried(&b.outline, &b.holes, &old, &windows(), None, &ground);
            assert!(c.window_buried > 0, "{c:?}");
        }
    }

    /// Regression (spec 4.8.11 (d), Black Forest north, 48.74672,8.34349):
    /// a narrow crest of the drawn ground ran past the door between two of
    /// the wall's samples (0.49 m apart), so the threshold stood at the
    /// samples' 208.58 m and the door 0.21 m under the drawn ground at its
    /// edge (208.80 m). The building's outline and the ground in front of
    /// its door as measured there. The door's ground is now read the way the
    /// check reads it: the door stays, and the mesh shows it on the ground.
    #[test]
    fn a_door_on_a_narrow_crest_of_the_ground_is_not_buried() {
        let (p0, p1) = (
            Vec2::new(28573.771, -91935.63),
            Vec2::new(28578.523, -91925.53),
        );
        let d = (p1 - p0).normalize();
        let o = Vec2::new(d.y, -d.x);
        let outline = vec![
            p0.to_array(),
            p1.to_array(),
            [28568.842, -91920.98],
            [28564.09, -91931.08],
        ];
        let b = Building {
            kind: BuildingKind::Other,
            outline,
            holes: vec![],
            base_y: 205.5,
            eave_y: 222.0,
            roof: Roof::Flat,
            tags: BuildingTags::default(),
            parts: Default::default(),
        };
        let style = style_id("blackforest");
        let styles = &crate::house_style::STYLES;
        let local = |x: f32, z: f32| {
            let p = Vec2::new(x, z) - p0;
            (p.dot(d), p.dot(o))
        };
        // Where the door goes on this site (wall 0, facing the road).
        let flat = |_: f32, _: f32| Some(208.0);
        let road = move |p: [f32; 2]| {
            let (s, t) = local(p[0], p[1]);
            Some(((p0 + d * s + o * 10.0).to_array(), (t - 10.0).abs() - 3.0))
        };
        let probe = SiteSource {
            ground: &flat,
            road: &road,
        };
        let seed = crate::house_style::seed_of(&b);
        let window = crate::house_style::window_style(&b, styles, style);
        let spot = {
            let site = Site::measure(&b.outline, &b.holes, &probe).unwrap();
            crate::house_style::door_spot(&b, &site, window, seed).expect("a door spot")
        };
        assert_eq!(spot.wall, 0);
        // The ground as measured: falling 0.84 m per m away from the wall,
        // a crest at the door's edge 0.6 m out, running diagonally (1.25 m
        // per m up to it along the wall, 0.77 m per m down after it).
        let crest = spot.a;
        let ground = move |x: f32, z: f32| {
            let (s, t) = local(x, z);
            let u = s - (crest - (t - crate::house_site::FRONT_M) / 3.0);
            let ridge = if u < 0.0 { 1.25 * u } else { -0.77 * u };
            Some(208.8 - 0.84 * (t - crate::house_site::FRONT_M) + ridge)
        };
        let src = SiteSource {
            ground: &ground,
            road: &road,
        };
        // Before: the wall's samples alone bury the door.
        let old_site = Site::measure(&b.outline, &b.holes, &src).unwrap();
        let old = sited(&b, &old_site, style);
        let c = count_buried(
            &b.outline,
            &b.holes,
            &old,
            &windows(),
            Some(&old_site),
            &ground,
        );
        assert_eq!(c.door_buried, 1, "the bug reproduced: {c:?}");
        // Now: one reading for the threshold and the check.
        let site = measure_site(&b, &src, styles, style, seed).unwrap();
        assert!(site.door.is_some());
        let h = sited(&b, &site, style);
        assert_eq!(h.footing.door.map(|d| usize::from(d.wall)), Some(0));
        let c = count_buried(&b.outline, &b.holes, &h, &windows(), Some(&site), &ground);
        assert_eq!(
            (c.window_buried, c.door_buried, c.doors),
            (0, 0, 1),
            "{c:?}"
        );
        // Where the rider sees it: the mesh's door stands on the ground.
        let mut m = MeshArrays::default();
        house_arrays_sited(
            &b,
            &h,
            Some(&site),
            Lod::Near,
            &windows(),
            &mut m,
            Vec3::ZERO,
        );
        let shown = shown_openings(&m, &ground);
        assert!(shown.iter().any(|s| s.0 == "door"), "{shown:?}");
        for (kind, bottom, g) in &shown {
            assert!(
                *bottom >= g - crate::house_site::BURIED_M,
                "{kind} at {bottom} under {g}"
            );
        }
    }

    /// Where just a storey of base shows, it is a basement storey with small
    /// windows downhill.
    #[test]
    fn a_steep_site_shows_basement_windows_downhill() {
        let ground = slope(0.2);
        let road = road_at(-8.0);
        let src = SiteSource {
            ground: &ground,
            road: &road,
        };
        let b = hillside_house(0.0, 12.0, &ground);
        let site = Site::measure(&b.outline, &b.holes, &src).unwrap();
        let h = sited(&b, &site, 0);
        let o = crate::house_site::openings(&b.outline, &b.holes, &h, &windows(), Some(&site));
        let basement: Vec<_> = o
            .iter()
            .filter(|o| o.kind == crate::house_site::OpeningKind::BasementWindow)
            .collect();
        assert!(!basement.is_empty());
        // On the downhill wall (edge 2 faces +z).
        assert!(basement.iter().all(|o| o.wall != 0));
        let c = count_buried(&b.outline, &b.holes, &h, &windows(), Some(&site), &ground);
        assert_eq!((c.window_buried, c.door_buried), (0, 0), "{c:?}");
    }

    fn mesh_of(b: &Building, h: &HouseSpec, site: &Site, lod: Lod) -> MeshArrays {
        let mut m = MeshArrays::default();
        house_arrays_sited(b, h, Some(site), lod, &windows(), &mut m, Vec3::ZERO);
        m
    }

    /// The tallest plain base the mesh shows above the ground in front of
    /// it: every face in the base's colour (not the ledge's), read every
    /// half metre along its upper edge.
    fn tallest_base(
        m: &MeshArrays,
        h: &HouseSpec,
        ground: &dyn Fn(f32, f32) -> Option<f32>,
    ) -> f32 {
        let colour = h.footing.base.unwrap().surface.colour;
        let mut tall = 0.0f32;
        for t in m.indices.chunks(3) {
            let ix = [t[0] as usize, t[1] as usize, t[2] as usize];
            if m.colors[ix[0]][..3] != colour[..] || m.normals[ix[0]][1].abs() > 0.1 {
                continue;
            }
            let p = ix.map(|i| Vec3::from(m.positions[i]));
            let n = Vec3::from(m.normals[ix[0]]) * crate::house_site::FRONT_M;
            let top = p[0].y.max(p[1].y).max(p[2].y);
            let foot = p[0].y.min(p[1].y).min(p[2].y);
            // The face's ends along the wall.
            let (a, c) = [(0, 1), (0, 2), (1, 2)]
                .map(|(i, j)| (p[i], p[j]))
                .into_iter()
                .max_by(|a, b| {
                    let l = |s: &(Vec3, Vec3)| (s.0 - s.1).with_y(0.0).length();
                    l(a).total_cmp(&l(b))
                })
                .unwrap();
            for j in 0..=40 {
                let q = a.lerp(c, j as f32 / 40.0) + n;
                let g = ground(q.x, q.z).unwrap().max(foot);
                tall = tall.max(top - g);
            }
        }
        tall
    }

    /// The upper edges of the base's faces on the walls facing `outward`.
    fn base_edges(m: &MeshArrays, h: &HouseSpec, outward: Vec3) -> Vec<f32> {
        let colour = h.footing.base.unwrap().surface.colour;
        let mut tops: Vec<f32> = m
            .indices
            .chunks(3)
            .filter(|t| {
                let i = t[0] as usize;
                m.colors[i][..3] == colour[..] && Vec3::from(m.normals[i]).dot(outward) > 0.99
            })
            .map(|t| {
                t.iter()
                    .map(|i| m.positions[*i as usize][1])
                    .fold(f32::MIN, f32::max)
            })
            .collect();
        tops.sort_by(f32::total_cmp);
        tops.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
        tops
    }

    /// The base is per side (spec 4.8.11, decision 2026-12-25): a block with
    /// its back in the hillside and its door at the road above has no plain
    /// base taller than a storey and the plinth on any wall, its valley wall
    /// carries windows down to its own ground, the base on the walls along
    /// the slope steps at the floor levels, nothing is buried, and roof and
    /// eaves stay where they were. With the switch off it is drawn as
    /// before, which the check counts as too tall.
    #[test]
    fn the_base_is_per_side_on_a_hillside() {
        use crate::house_site::{PLINTH_M, base_limit};
        for grade in [0.5f32, 0.9, 1.4] {
            let ground = slope(grade);
            let road = road_at(-8.0);
            let src = SiteSource {
                ground: &ground,
                road: &road,
            };
            let mut b = hillside_house(0.0, 14.0, &ground);
            b.kind = BuildingKind::Apartments;
            let site = Site::measure(&b.outline, &b.holes, &src).unwrap();
            let h = sited(&b, &site, style_id("alpine"));
            assert!(h.footing.per_side);
            let mut old = h;
            old.footing.per_side = false;
            let (m, before) = (
                mesh_of(&b, &h, &site, Lod::Near),
                mesh_of(&b, &old, &site, Lod::Near),
            );
            let limit = base_limit(&h);
            let s = h.lower_storey_m();
            assert!((limit - s - PLINTH_M).abs() < 1e-4);
            // Before: one base as tall as the hill.
            assert!(tallest_base(&before, &old, &ground) > 2.0 * limit);
            // Now: per side.
            let tall = tallest_base(&m, &h, &ground);
            assert!(tall <= limit + 0.02, "{tall} over {limit} (grade {grade})");
            let far = mesh_of(&b, &h, &site, Lod::Far);
            assert!(tallest_base(&far, &h, &ground) <= limit + 0.5);
            // The valley wall's lowest windows stand on its own ground.
            let valley = b.outline[2][1];
            let g = ground(6.0, valley + crate::house_site::FRONT_M).unwrap();
            let shown = shown_openings(&m, &ground);
            let low = |v: &[(&str, f32, f32)]| {
                v.iter()
                    .filter(|o| o.0 == "window" && (o.2 - g).abs() < 0.05)
                    .map(|o| o.1)
                    .fold(f32::MAX, f32::min)
            };
            assert!(low(&shown) - g <= limit + 1.0, "{} over {g}", low(&shown));
            let was = shown_openings(&before, &ground);
            assert!(low(&was) - g > limit + 1.0);
            // … and one row per storey between.
            let rows = |v: &[(&str, f32, f32)]| {
                let mut r: Vec<f32> = v
                    .iter()
                    .filter(|o| (o.2 - g).abs() < 0.05)
                    .map(|o| o.1)
                    .collect();
                r.sort_by(f32::total_cmp);
                r.dedup_by(|a, b| (*a - *b).abs() < 0.05);
                r
            };
            let r = rows(&shown);
            assert!(r.len() > rows(&was).len());
            assert!(r.windows(2).all(|w| w[1] - w[0] < s + 0.2), "{r:?}");
            for (kind, bottom, g) in &shown {
                assert!(*bottom >= g - crate::house_site::BURIED_M, "{kind}");
            }
            // The walls along the slope: the base steps at floor levels.
            let tops = base_edges(&m, &h, Vec3::X);
            assert!(tops.len() >= 3, "{tops:?}");
            for t in &tops {
                let k = (h.ground_y - t) / s;
                assert!((k - k.round()).abs() < 1e-2, "{t} is no floor level");
            }
            assert_eq!(base_edges(&before, &old, Vec3::X).len(), 1);
            // The roof and everything from the ground floor up is unmoved.
            let above = |m: &MeshArrays| {
                let mut v: Vec<[i32; 3]> = m
                    .positions
                    .iter()
                    .filter(|p| p[1] > h.ground_y + 0.01)
                    .map(|p| p.map(|c| (c * 1000.0).round() as i32))
                    .collect();
                v.sort_unstable();
                v
            };
            assert_eq!(above(&m), above(&before));
            // The check: nothing found as drawn, the old base counted.
            let count = |h: &HouseSpec| {
                count_buried(&b.outline, &b.holes, h, &windows(), Some(&site), &ground)
            };
            let c = count(&h);
            assert_eq!((c.window_buried, c.door_buried, c.base_over), (0, 0, 0));
            assert_eq!(c.lowered, 1);
            assert!(c.base_max <= limit + 0.02, "{}", c.base_max);
            let c = count(&old);
            assert_eq!((c.lowered, c.base_over_buildings), (0, 1));
            assert_eq!(c.base_over, 3, "the valley wall and both sides");
            assert!((c.base_max - tallest_base(&before, &old, &ground)).abs() < 0.3);
        }
    }

    /// Regression (the report of 2026-12-25, Andorra la Vella, a building
    /// at -6686,37 between two streets): the road in front of its uphill
    /// wall is 1.5 m away, the one below 2.8 m, so the ground floor stands
    /// at the upper street and the wall over the lower one was a plain base
    /// 15.9 m tall. The outline and the ground at its walls as measured
    /// there. Now that wall has windows down to the lower street.
    #[test]
    fn an_andorran_block_between_two_streets_has_windows_down_to_the_lower_one() {
        let outline = vec![
            [-6668.94, 34.523384],
            [-6679.936, 52.692028],
            [-6703.1484, 39.06787],
            [-6692.1553, 20.577095],
        ];
        let b = Building {
            kind: BuildingKind::Other,
            outline: outline.clone(),
            holes: vec![],
            base_y: 1232.6,
            eave_y: 1251.5,
            roof: Roof::Flat,
            tags: BuildingTags::default(),
            parts: Default::default(),
        };
        // Across the building from the lower street's wall (3) to the upper
        // one's (1): 1233.2 m up to 1248.7 m, falling 1.2 m along it.
        let p = |i: usize| Vec2::from(outline[i]);
        let along = (p(0) - p(3)).normalize();
        let up = Vec2::new(-along.y, along.x);
        let deep = (p(1) - p(0)).dot(up);
        assert!(deep > 20.0);
        let ground = move |x: f32, z: f32| {
            let q = Vec2::new(x, z) - p(3);
            let (s, t) = (q.dot(along), q.dot(up));
            Some(1233.4 + (t / deep).clamp(0.0, 1.0) * 15.5 - 0.03 * s)
        };
        let road = move |x: [f32; 2]| {
            let t = (Vec2::from(x) - p(3)).dot(up);
            let (lower, upper) = (-5.8 - t, t - deep - 4.5);
            let edge = |d: f32| (d.abs() - 3.0).max(0.0);
            let (d, to) = if edge(upper) < edge(lower) {
                (edge(upper), -upper)
            } else {
                (edge(lower), lower)
            };
            (d < 20.0).then_some(((Vec2::from(x) + up * to).to_array(), d))
        };
        let src = SiteSource {
            ground: &ground,
            road: &road,
        };
        let styles = &crate::house_style::STYLES;
        let style = styles.select(Some("Europe/Andorra"), (42.54, 1.52), 1230.0);
        let seed = crate::house_style::seed_of(&b);
        let site = measure_site(&b, &src, styles, style, seed).unwrap();
        assert_eq!(site.road_wall().map(|w| w.0), Some(1), "the upper street");
        let h = sited(&b, &site, style);
        let mut old = h;
        old.footing.per_side = false;
        let (m, before) = (
            mesh_of(&b, &h, &site, Lod::Near),
            mesh_of(&b, &old, &site, Lod::Near),
        );
        assert!(tallest_base(&before, &old, &ground) > 14.0, "the report");
        let limit = crate::house_site::base_limit(&h);
        let tall = tallest_base(&m, &h, &ground);
        assert!(tall <= limit + 0.02, "{tall} over {limit}");
        // Windows over the lower street, from its own ground up.
        let low = |m: &MeshArrays| {
            shown_openings(m, &ground)
                .iter()
                .filter(|o| o.0 == "window" && o.2 < 1234.5)
                .map(|o| o.1 - o.2)
                .fold(f32::MAX, f32::min)
        };
        assert!(low(&before) > 13.0);
        assert!(low(&m) < limit + 1.0 && low(&m) > 0.3, "{}", low(&m));
        let c = count_buried(&b.outline, &b.holes, &h, &windows(), Some(&site), &ground);
        assert_eq!((c.window_buried, c.door_buried, c.base_over), (0, 0, 0));
        let top = |m: &MeshArrays| y_range(m).1;
        assert_eq!(top(&m), top(&before));
    }

    /// The base's upper edge at `s` metres along the wall from `a` to `c`
    /// (its faces read from the mesh); `None`: no base drawn there.
    fn drawn_base_top(m: &MeshArrays, h: &HouseSpec, a: Vec2, c: Vec2, s: f32) -> Option<f32> {
        let colour = h.footing.base.unwrap().surface.colour;
        let dir = (c - a).normalize();
        let out = Vec3::new(dir.y, 0.0, -dir.x);
        m.indices
            .chunks(3)
            .filter(|t| {
                let i = t[0] as usize;
                m.colors[i][..3] == colour[..] && Vec3::from(m.normals[i]).dot(out) > 0.99
            })
            .filter_map(|t| {
                let p = [0, 1, 2].map(|k| {
                    let p = Vec3::from(m.positions[t[k] as usize]);
                    let q = Vec2::new(p.x, p.z) - a;
                    (q.dot(dir), q.dot(Vec2::new(out.x, out.z)), p.y)
                });
                let on = p.iter().all(|q| q.1.abs() < PART_INSET_M + 0.01);
                let lo = p.iter().map(|q| q.0).fold(f32::MAX, f32::min);
                let hi = p.iter().map(|q| q.0).fold(f32::MIN, f32::max);
                (on && lo <= s && s <= hi).then(|| p.iter().map(|q| q.2).fold(f32::MIN, f32::max))
            })
            .reduce(f32::max)
    }

    /// The check reads the wall plans, the rider sees the meshes: on every
    /// wall both have the same base – with a courtyard, a wall 0.4 m long,
    /// an attached house on the same slope, corners whose walls step
    /// differently, and parts, on top of their outline and instead of it –
    /// and none is taller than a storey and the plinth in any level of
    /// detail.
    #[test]
    fn the_checks_base_is_the_drawn_base_with_parts_and_courtyards() {
        use crate::house_site::{base_limit, base_pieces, wall_plans};
        let ground = |x: f32, z: f32| Some(100.0 - 0.6 * z - 0.15 * x);
        let road = road_at(-8.0);
        let src = SiteSource {
            ground: &ground,
            road: &road,
        };
        let styles = &crate::house_style::STYLES;
        let style = style_id("alpine");
        let block = |outline: Vec<[f32; 2]>, holes: Vec<Vec<[f32; 2]>>| Building {
            kind: BuildingKind::Apartments,
            outline,
            holes,
            eave_y: 112.0,
            roof: Roof::Flat,
            ..hillside_house(0.0, 24.0, &ground)
        };
        // A jog of 0.4 m in the east wall and a courtyard (clockwise).
        let mut main = block(
            vec![
                [0.0, 0.0],
                [24.0, 0.0],
                [24.0, 11.0],
                [23.6, 11.0],
                [23.6, 24.0],
                [0.0, 24.0],
            ],
            vec![vec![[8.0, 8.0], [8.0, 16.0], [16.0, 16.0], [16.0, 8.0]]],
        );
        main.parts.list = vec![
            // Along the valley wall, and across the slope.
            block(
                vec![[0.0, 16.0], [23.6, 16.0], [23.6, 24.0], [0.0, 24.0]],
                vec![],
            ),
            block(
                vec![[0.0, 0.0], [8.0, 0.0], [8.0, 24.0], [0.0, 24.0]],
                vec![],
            ),
        ];
        let next_door = block(
            vec![[-10.0, 0.0], [0.0, 0.0], [0.0, 24.0], [-10.0, 24.0]],
            vec![],
        );
        for b in [&main, &next_door] {
            let site = measure_site(b, &src, styles, style, 7).unwrap();
            let look = crate::house_style::HouseLook::default();
            let resolve = |p: &Building, s: &Site, given| {
                crate::house_style::resolve_sited(p, 7, None, styles, style, &look, Some(s), given)
            };
            let h = resolve(b, &site, None);
            let given = crate::house_style::Given {
                ground_y: h.ground_y,
                mean: site.mean,
                high: site.high,
                raise: h.footing.raise,
            };
            let mut drawn = vec![(b, site, h, 0.0)];
            for p in &b.parts.list {
                let s = measure_site(p, &src, styles, style, 7).unwrap();
                let ph = resolve(p, &s, Some(given));
                assert_eq!(ph.ground_y, h.ground_y, "one ground floor");
                drawn.push((p, s, ph, PART_INSET_M));
            }
            let (mut read, mut steps) = (0, 0);
            for (p, s, ph, extra) in &drawn {
                let mesh = |lod| {
                    let mut m = MeshArrays::default();
                    house_arrays_inset(p, ph, Some(s), lod, *extra, &windows(), &mut m, Vec3::ZERO);
                    m
                };
                let near = mesh(Lod::Near);
                let limit = base_limit(ph);
                assert!(tallest_base(&near, ph, &ground) <= limit + 0.1);
                for lod in [Lod::Mid, Lod::Far] {
                    assert!(tallest_base(&mesh(lod), ph, &ground) <= limit + 0.5);
                }
                let plans = wall_plans(&p.outline, &p.holes, ph, &windows(), Some(s));
                let pieces = base_pieces(&plans, ph, Some(s));
                assert!(!pieces.is_empty());
                for q in &pieces {
                    let ring = if q.ring == 0 {
                        &p.outline
                    } else {
                        &p.holes[q.ring - 1]
                    };
                    let a = Vec2::from(ring[q.wall]);
                    let c = Vec2::from(ring[(q.wall + 1) % ring.len()]);
                    let mid = (q.a + q.b) / 2.0;
                    match drawn_base_top(&near, ph, a, c, mid) {
                        Some(top) => {
                            assert!((top - q.top).abs() < 1e-3, "{top} for {q:?}");
                            read += 1;
                            steps += usize::from(top < ph.ground_y - 1.0);
                        }
                        // No base drawn: the whole wall's ground lies at or
                        // above the ground floor.
                        None => {
                            let (lo, _) = s.wall(q.ring, q.wall).unwrap().span(0.0, 99.0).unwrap();
                            assert!(lo >= ph.ground_y - 0.02, "no base for {q:?}");
                        }
                    }
                }
                let c = count_buried(&p.outline, &p.holes, ph, &windows(), Some(s), &ground);
                assert_eq!((c.window_buried, c.door_buried, c.base_over), (0, 0, 0));
            }
            assert!(read > 10 && steps > 5, "{read} pieces, {steps} lowered");
        }
    }

    /// A garage door at the lower level of a hillside house: the base's
    /// ledge stops at the door instead of lying across it (it stands
    /// further out than the leaf).
    #[test]
    fn the_ledge_stops_at_a_garage_door() {
        use crate::house_style::{GarageDoor, GarageKind};
        let ground = slope(0.6);
        let road = road_at(-8.0);
        let src = SiteSource {
            ground: &ground,
            road: &road,
        };
        let b = hillside_house(0.0, 10.0, &ground);
        let site = Site::measure(&b.outline, &b.holes, &src).unwrap();
        let mut h = sited(&b, &site, style_id("alpine"));
        let foot = ground(6.0, 10.0 + crate::house_site::FRONT_M).unwrap();
        let (at_m, width_m, height_m) = (4.0, 2.4, 2.1);
        h.footing.garage = Some(GarageDoor {
            wall: 2,
            at_m,
            width_m,
            height_m,
            bottom: foot,
            kind: GarageKind::Swing,
            surface: Surface {
                layer: Layer::Timber,
                colour: [0.3, 0.2, 0.1],
            },
        });
        // The ledge's stretches in front of the valley wall (along it from
        // its first corner at x = 12) at the height of the door.
        let ledge = |h: &HouseSpec| {
            let m = mesh_of(&b, h, &site, Lod::Near);
            let colour = h.footing.base.unwrap().ledge;
            m.indices
                .chunks(3)
                .filter(|t| {
                    let i = t[0] as usize;
                    m.colors[i][..3] == colour[..] && m.normals[i][2] > 0.99
                })
                .map(|t| {
                    let p = [0, 1, 2].map(|k| m.positions[t[k] as usize]);
                    let f = |i: usize, g: fn(f32, f32) -> f32| {
                        p.iter().map(|q| q[i]).reduce(g).unwrap()
                    };
                    (
                        12.0 - f(0, f32::max),
                        12.0 - f(0, f32::min),
                        f(1, f32::min),
                        f(1, f32::max),
                    )
                })
                .collect::<Vec<_>>()
        };
        let across = |l: &[(f32, f32, f32, f32)]| {
            l.iter()
                .filter(|(a, c, lo, hi)| {
                    *a < at_m + width_m / 2.0
                        && *c > at_m - width_m / 2.0
                        && *lo < foot + height_m
                        && *hi > foot
                })
                .count()
        };
        // Every height of the ground floor over the ground: the ledge comes
        // to lie at the door's height, below its foot or over it.
        let (mut cut, mut whole) = (0, 0);
        for k in 0..30 {
            let mut g = h;
            g.ground_y = foot + 1.0 + 0.2 * k as f32;
            let l = ledge(&g);
            assert!(!l.is_empty());
            assert_eq!(
                across(&l),
                0,
                "ground floor {} over the door",
                g.ground_y - foot
            );
            let full = l.iter().map(|v| v.1 - v.0).fold(0.0, f32::max);
            if full > 11.9 {
                whole += 1;
            } else {
                cut += 1;
                // Still there on both sides of the door.
                assert!(l.iter().any(|v| v.0 < 0.1) && l.iter().any(|v| v.1 > 11.9));
            }
        }
        assert!(cut > 5 && whole > 2, "{cut} cut, {whole} whole");
    }

    /// Regression: a cleft of the drawn ground between two of the wall's
    /// samples, deeper than the walls' old foot (half a metre under the
    /// lowest sample): the storeys came down to the cleft while the wall
    /// ended above its ground, the base upside down in the façade. The foot
    /// goes under the cleft.
    #[test]
    fn the_walls_foot_goes_under_a_cleft_between_the_samples() {
        for step in 0..20 {
            // At x = 3.0 on the valley wall, between its samples.
            let deep = 0.6 + 0.05 * step as f32;
            let cleft = move |x: f32, z: f32| {
                let c = (1.0 - 5.0 * (x - 3.0).abs()).max(0.0) * 1.2;
                Some(100.0 - 0.6 * z - (c * deep).min(deep))
            };
            let road = road_at(-8.0);
            let src = SiteSource {
                ground: &cleft,
                road: &road,
            };
            let b = hillside_house(0.0, 10.0, &cleft);
            let site = Site::measure(&b.outline, &b.holes, &src).unwrap();
            let h = sited(&b, &site, style_id("alpine"));
            let g = cleft(3.0, 10.0 + crate::house_site::FRONT_M).unwrap();
            assert!(h.wall_bottom < g - 0.3, "foot {} over {g}", h.wall_bottom);
            for lod in [Lod::Near, Lod::Mid, Lod::Far] {
                let m = mesh_of(&b, &h, &site, lod);
                for t in base_edges(&m, &h, Vec3::Z) {
                    assert!(t > h.wall_bottom + 0.1, "{t} under {}", h.wall_bottom);
                }
            }
            let c = count_buried(&b.outline, &b.holes, &h, &windows(), Some(&site), &cleft);
            assert_eq!((c.window_buried, c.base_over), (0, 0));
        }
    }

    /// The base per side changes nothing where no wall shows a storey and
    /// the plinth below the ground floor: flat ground, gentle slopes, a
    /// road below the house. Same plans, same meshes, byte for byte.
    #[test]
    fn on_flat_ground_the_base_per_side_changes_nothing() {
        for (grade, road_z) in [(0.0, -8.0), (0.1, -8.0), (0.2, -8.0), (0.5, 22.0)] {
            let ground = slope(grade);
            let road = road_at(road_z);
            let src = SiteSource {
                ground: &ground,
                road: &road,
            };
            for i in 0..12 {
                let b = hillside_house(i as f32 * 31.0, 10.0, &ground);
                let site = Site::measure(&b.outline, &b.holes, &src).unwrap();
                let h = sited(&b, &site, style_id("blackforest"));
                let mut old = h;
                old.footing.per_side = false;
                let plans = |h: &HouseSpec| {
                    crate::house_site::wall_plans(&b.outline, &b.holes, h, &windows(), Some(&site))
                };
                assert_eq!(plans(&h), plans(&old));
                for lod in [Lod::Near, Lod::Mid, Lod::Far] {
                    let (m, o) = (mesh_of(&b, &h, &site, lod), mesh_of(&b, &old, &site, lod));
                    assert_eq!(m.positions, o.positions);
                    assert_eq!(m.uvs, o.uvs);
                    assert_eq!(m.uvs_b, o.uvs_b);
                    assert_eq!(m.colors, o.colors);
                    assert_eq!(m.indices, o.indices);
                }
            }
        }
    }

    /// Q3 (a): the entrances are stable per building and follow the region
    /// (more roller shutters in Tenerife, more garages in the Black
    /// Forest); garage doors and shutters only on the wall facing a road,
    /// never without a road.
    #[test]
    fn entrances_are_stable_follow_the_region_and_face_the_road() {
        use crate::house_style::GroundFloor;
        let ground = |_: f32, _: f32| Some(400.0);
        let road = road_at(-6.0);
        let src = SiteSource {
            ground: &ground,
            road: &road,
        };
        let none = |_: [f32; 2]| None;
        let lonely = SiteSource {
            ground: &ground,
            road: &none,
        };
        let count = |style: usize| {
            let mut n = std::collections::BTreeMap::new();
            for i in 0..400 {
                let b = hillside_house(i as f32 * 17.3, 9.0, &ground);
                let site = Site::measure(&b.outline, &b.holes, &src).unwrap();
                let h = sited(&b, &site, style);
                assert_eq!(h, sited(&b, &site, style), "stable");
                if let Some(g) = h.footing.garage {
                    assert_eq!(usize::from(g.wall), 0, "faces the road");
                    assert!((g.bottom - 400.0).abs() < 1e-3);
                }
                *n.entry(h.footing.entrance).or_insert(0) += 1;
                let alone = Site::measure(&b.outline, &b.holes, &lonely).unwrap();
                assert_eq!(sited(&b, &alone, style).footing.garage, None);
            }
            n
        };
        let canary = count(style_id("canary"));
        let forest = count(style_id("blackforest"));
        let get = |m: &std::collections::BTreeMap<GroundFloor, i32>, k| *m.get(&k).unwrap_or(&0);
        assert!(get(&canary, GroundFloor::Shutter) > get(&forest, GroundFloor::Shutter));
        assert!(get(&forest, GroundFloor::Garage) > get(&canary, GroundFloor::Garage));
        for m in [&canary, &forest] {
            assert!(get(m, GroundFloor::Door) > 80, "{m:?}");
        }
    }

    /// The base colour follows the wall: always darker, and a different
    /// wall gives a different base.
    #[test]
    fn the_base_colour_follows_the_wall() {
        use crate::house_style::{luminance, match_base};
        let walls = [
            [0.9, 0.85, 0.7],
            [0.7, 0.4, 0.3],
            [0.3, 0.3, 0.32],
            [0.95, 0.95, 0.95],
        ];
        let stone = [0.5, 0.47, 0.4];
        let mut seen = Vec::new();
        for w in walls {
            let b = match_base(stone, w);
            assert!(luminance(b) <= 0.75 * luminance(w) + 1e-4, "{b:?} on {w:?}");
            seen.push(b);
        }
        seen.dedup();
        assert_eq!(seen.len(), walls.len());
        // On real buildings: many bases, never one grey for all.
        let ground = slope(0.15);
        let road = road_at(-8.0);
        let src = SiteSource {
            ground: &ground,
            road: &road,
        };
        let mut colours = Vec::new();
        for i in 0..60 {
            let b = hillside_house(i as f32 * 23.0, 10.0, &ground);
            let site = Site::measure(&b.outline, &b.holes, &src).unwrap();
            let h = sited(&b, &site, style_id("blackforest"));
            let base = h.footing.base.unwrap();
            assert!(luminance(base.surface.colour) < luminance(h.wall.colour));
            colours.push(base.surface.colour.map(|v| (v * 1000.0) as i32));
        }
        colours.sort();
        colours.dedup();
        assert!(colours.len() > 5, "{colours:?}");
    }

    /// Without a site (old packages, tests) a building is drawn exactly as
    /// before.
    #[test]
    fn without_a_site_nothing_changes() {
        let b = building(Roof::Gabled { height_m: 4.0 });
        let s = &crate::house_style::STYLES;
        let look = crate::house_style::HouseLook::default();
        let a = crate::house_style::resolve(&b, None, s, 0, &look);
        assert_eq!(a.footing, Default::default());
        assert_eq!(a.ground_y, b.base_y + crate::house_style::SINK_M);
        assert_eq!(a.eave_y, b.eave_y);
    }

    /// Regression (Liechtenstein, a brown house on a hillside, 2026-12-25):
    /// the window guard read the ground across the glass only, and only
    /// 0.6 m in front of the wall, so the shutter of a low window stood in
    /// the slope beside it. Every window the mesh shows is clear of the
    /// ground across its whole width with the shutters, in front of the
    /// wall and at it.
    #[test]
    fn windows_with_their_shutters_stand_clear_of_the_ground() {
        use crate::house_site::{FRONT_M, SILL_CLEAR_M};
        let mut low = 0;
        for (along, away) in [(0.3f32, 0.3f32), (0.6, 0.5), (0.9, 0.2), (-0.7, 0.9)] {
            let ground = move |x: f32, z: f32| Some(100.0 - along * x - away * z);
            let road = road_at(-8.0);
            let src = SiteSource {
                ground: &ground,
                road: &road,
            };
            for style in ["alpine", "blackforest"] {
                for i in 0..6 {
                    let b = hillside_house(i as f32 * 3.7, 9.0 + i as f32, &ground);
                    let site = Site::measure(&b.outline, &b.holes, &src).unwrap();
                    let h = sited(&b, &site, style_id(style));
                    for lod in [Lod::Near, Lod::Mid] {
                        for o in shown_places(&mesh_of(&b, &h, &site, lod)) {
                            if o.kind != "window" {
                                continue;
                            }
                            let dir = Vec3::new(-o.normal.z, 0.0, o.normal.x);
                            for k in 0..=20 {
                                let t = (k as f32 / 20.0 - 0.5) * o.width;
                                for out in [0.0, FRONT_M] {
                                    let q = o.at + dir * t + o.normal * out;
                                    let clear = o.at.y - ground(q.x, q.z).unwrap();
                                    // The middle level's wall stands 0.15 m
                                    // inside, on this slope a little higher.
                                    let slack = if lod == Lod::Near { 0.02 } else { 0.16 };
                                    assert!(
                                        clear >= SILL_CLEAR_M - slack,
                                        "{lod:?} {style} {i}: {clear} m over the ground, {o:?}"
                                    );
                                    low += usize::from(clear < 1.0);
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(low > 100, "windows near the ground: {low}");
    }

    /// Regression (Andorra, a long block beside its garage door,
    /// 2026-12-25): the ground rises along the wall, so only the bay at its
    /// low end showed enough base, with one small basement window alone in
    /// a plain patch. Basement windows are drawn in rows of two or more,
    /// or as the one window of a wall one bay wide.
    #[test]
    fn no_basement_window_stands_alone_in_a_plain_patch() {
        let road = road_at(-8.0);
        // The glass panes of the mesh on the valley wall: (x, sill).
        let panes = |b: &Building, h: &HouseSpec, site: &Site| {
            let m = mesh_of(b, h, site, Lod::Near);
            let mut v: Vec<(f32, f32)> = m
                .indices
                .chunks(3)
                .filter(|q| {
                    let i = q[0] as usize;
                    decode_uv_b(m.uvs_b[i]).0 == Layer::Glass as u32 && m.normals[i][2] > 0.99
                })
                .map(|q| {
                    let p = |i: &u32| m.positions[*i as usize];
                    let xs = || q.iter().map(|i| p(i)[0]);
                    let x = xs().fold(f32::MAX, f32::min) + xs().fold(f32::MIN, f32::max);
                    (x / 2.0, q.iter().map(|i| p(i)[1]).fold(f32::MAX, f32::min))
                })
                .collect();
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
            v.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-3);
            v
        };
        let (mut rows, mut dropped) = (0, 0);
        for step in 0..48 {
            // Level at the road, 2.0 – 4.3 m lower along the valley wall,
            // rising 0.04 or 0.12 m per metre from its low end.
            let deep = 2.0 + 0.1 * (step / 2) as f32;
            let rise = [0.04, 0.12][step % 2];
            let ground = move |x: f32, z: f32| {
                Some(100.0 - (z / 10.0).clamp(0.0, 1.0) * (deep - rise * x).max(0.0))
            };
            let src = SiteSource {
                ground: &ground,
                road: &road,
            };
            let mut b = hillside_house(0.0, 10.0, &ground);
            b.outline[1][0] = 24.0;
            b.outline[2][0] = 24.0;
            let site = Site::measure(&b.outline, &b.holes, &src).unwrap();
            let h = sited(&b, &site, style_id("pyrenean"));
            let g = site.wall(0, 2).unwrap();
            let v = panes(&b, &h, &site);
            for p in &v {
                assert!(
                    v.iter()
                        .any(|q| q != p && (q.0 - p.0).abs() < 4.5 && (q.1 - p.1).abs() < 0.01),
                    "a lone basement window at {p:?} of {v:?}"
                );
            }
            rows += usize::from(!v.is_empty());
            let tall = h.ground_y - g.span(0.0, g.len).unwrap().0;
            dropped += usize::from(v.is_empty() && tall > crate::house_site::BASEMENT_M);
        }
        assert!(rows > 0 && dropped > 0, "{rows} rows, {dropped} plain");
        // A wall one bay wide keeps its window.
        let ground = |_: f32, z: f32| Some(100.0 - 0.3 * z.clamp(0.0, 10.0));
        let src = SiteSource {
            ground: &ground,
            road: &road,
        };
        let mut b = hillside_house(0.0, 10.0, &ground);
        b.outline[1][0] = 3.4;
        b.outline[2][0] = 3.4;
        let site = Site::measure(&b.outline, &b.holes, &src).unwrap();
        let h = sited(&b, &site, style_id("pyrenean"));
        assert_eq!(panes(&b, &h, &site).len(), 1);
    }

    /// One wall plan for every level of detail: the steps of the base and
    /// the windows stand at the same place in the near, the middle and the
    /// far meshes (the coarser levels planned their own, shorter walls:
    /// other bays, and far pieces of 3 m instead of the window bays, so the
    /// steps jumped when the level changed).
    #[test]
    fn every_level_of_detail_draws_the_same_steps_and_windows() {
        let road = road_at(-8.0);
        let ground = |x: f32, z: f32| Some(100.0 - 0.45 * z - 0.35 * x);
        let src = SiteSource {
            ground: &ground,
            road: &road,
        };
        // The drawn base on the walls facing `n`: (from, to, top) along it.
        let base = |m: &MeshArrays, h: &HouseSpec, n: Vec3| {
            let dir = Vec3::new(-n.z, 0.0, n.x);
            let colour = h.footing.base.unwrap().surface.colour;
            let mut v: Vec<(f32, f32, f32)> = m
                .indices
                .chunks(3)
                .filter(|t| {
                    let i = t[0] as usize;
                    m.colors[i][..3] == colour[..] && Vec3::from(m.normals[i]).dot(n) > 0.99
                })
                .map(|t| {
                    let p = [0, 1, 2].map(|k| Vec3::from(m.positions[t[k] as usize]));
                    let s = p.map(|p| p.dot(dir));
                    (
                        s.into_iter().fold(f32::MAX, f32::min),
                        s.into_iter().fold(f32::MIN, f32::max),
                        p.iter().map(|p| p.y).fold(f32::MIN, f32::max),
                    )
                })
                .collect();
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
            v.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-3);
            v
        };
        let (mut steps, mut seen) = (0, 0);
        for i in 0..24 {
            // Widths of 7.3 – 20 m: the bays' rounding differs between a
            // wall and the shorter one 0.15 or 0.4 m inside it.
            let (w, d) = (7.3 + 0.55 * i as f32, 8.1 + 0.37 * i as f32);
            let mut b = hillside_house(0.0, d, &ground);
            b.outline = vec![[0.0, 0.0], [w, 0.0], [w, d], [0.0, d]];
            // … and a corner standing in, whose walls get longer inside.
            if i % 2 == 1 {
                b.outline = vec![
                    [0.0, 0.0],
                    [w, 0.0],
                    [w, d],
                    [w * 0.5, d],
                    [w * 0.5, d * 0.6],
                    [0.0, d * 0.6],
                ];
                b.roof = Roof::Flat;
            }
            let site = Site::measure(&b.outline, &b.holes, &src).unwrap();
            let h = sited(&b, &site, style_id("alpine"));
            let near = mesh_of(&b, &h, &site, Lod::Near);
            for lod in [Lod::Mid, Lod::Far] {
                let m = mesh_of(&b, &h, &site, lod);
                for n in [Vec3::X, Vec3::Z, Vec3::NEG_X, Vec3::NEG_Z] {
                    let (a, c) = (base(&near, &h, n), base(&m, &h, n));
                    assert_eq!(a.len(), c.len(), "house {i} {lod:?} {n}: {a:?} {c:?}");
                    for (p, q) in a.iter().zip(&c) {
                        assert!((p.2 - q.2).abs() < 1e-3, "house {i} {lod:?}: {p:?} {q:?}");
                    }
                    for (p, q) in a.windows(2).zip(c.windows(2)) {
                        // A step within a wall (not a corner of the house).
                        if (p[0].1 - p[1].0).abs() < 1e-3 && (p[0].2 - p[1].2).abs() > 0.1 {
                            let corner = i % 2 == 1
                                && (p[1].0.abs() - w * 0.5)
                                    .abs()
                                    .min((p[1].0.abs() - d * 0.6).abs())
                                    < 1e-2;
                            assert!(
                                corner || (p[1].0 - q[1].0).abs() < 1e-2,
                                "house {i} {lod:?} {n}: the step at {} is at {}",
                                p[1].0,
                                q[1].0
                            );
                            steps += 1;
                        }
                    }
                }
            }
            // The windows, near and middle.
            let places = |m: &MeshArrays| {
                let mut v: Vec<[i32; 4]> = shown_places(m)
                    .iter()
                    .map(|o| {
                        let dir = Vec3::new(-o.normal.z, 0.0, o.normal.x);
                        [
                            (o.normal.x + 2.0 * o.normal.z).round() as i32,
                            (o.at.dot(dir) * 100.0).round() as i32,
                            (o.at.y * 100.0).round() as i32,
                            (o.width * 100.0).round() as i32,
                        ]
                    })
                    .collect();
                v.sort_unstable();
                v.dedup();
                v
            };
            let (a, c) = (places(&near), places(&mesh_of(&b, &h, &site, Lod::Mid)));
            assert_eq!(a.len(), c.len(), "house {i}");
            for p in &a {
                assert!(
                    c.iter().any(|q| (0..4).all(|k| (p[k] - q[k]).abs() <= 1)),
                    "house {i}: the window {p:?} is not in {c:?}"
                );
            }
            seen += a.len();
        }
        assert!(steps > 40 && seen > 200, "{steps} steps, {seen} windows");
    }
}
