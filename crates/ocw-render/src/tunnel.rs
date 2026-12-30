//! Tunnels (spec §3.2 "Camera and avatar", §4.3): where the local rider's
//! road runs below the terrain surface.
//!
//! The world builder leaves the terrain natural above OSM `tunnel=*` roads
//! (it is not conformed to them, and they get no road strip), so in a tunnel
//! the road and the rider are inside the hill. Without help the camera
//! would stay above the terrain and the rider would be hidden for the whole
//! tunnel. Here the renderer finds those stretches itself, from the track
//! and the ground height – the terrain more than [`COVER_M`] above the road
//! centre – so it works for every kind of track (route files, package
//! routes, free ride) and needs no extra package data:
//!
//! - **Tube:** each stretch gets a simple tunnel tube (floor, walls, arch;
//!   unlit, dark, a strip of lamps along the crown) that reaches
//!   [`PORTAL_M`] out of the hill at both ends as a portal.
//! - **Camera:** in and around a stretch the camera leaves the chase orbit
//!   and follows close behind the rider on the road centre inside the tube
//!   ([`tunnel_eye`], under the hillside at the entry portal); terrain and
//!   buildings above do not lift it. It blends
//!   in from [`ENTER_AHEAD_M`] before the portal and out [`LEAVE_AFTER_M`]
//!   after the exit, smoothed over about half a second.

use std::collections::HashMap;

use bevy::prelude::*;
use ocw_world::Track;

use crate::tunnel_material::TunnelLitMaterial;
use crate::world::SceneEntity;
use crate::{Ground, RideView, to_vec3};

/// The road counts as underground where the terrain is this much above
/// the road surface (m). Conformed terrain lies below the road.
pub const COVER_M: f64 = 0.5;
/// Sampling step along the track when looking for tunnels (m).
pub const SCAN_STEP_M: f64 = 2.0;
/// Covered stretches closer than this are one tunnel (m).
pub const MERGE_GAP_M: f64 = 20.0;
/// Shorter covered stretches are terrain artefacts, not tunnels (m).
pub const MIN_TUNNEL_M: f64 = 10.0;
/// The tube reaches this far beyond the covered stretch (portal, m).
pub const PORTAL_M: f64 = 4.0;
/// Tube: walls this high above the road, the arch's crown at
/// [`TUBE_CROWN_M`], and [`TUBE_SIDE_M`] beside the road edge (the
/// shared cross-section of [`ocw_world::tunnels`]).
pub const TUBE_WALL_M: f64 = ocw_world::tunnels::WALL_M;
pub const TUBE_CROWN_M: f64 = ocw_world::tunnels::CROWN_M;
pub const TUBE_SIDE_M: f64 = ocw_world::tunnels::SIDE_M;
/// Tunnels of the package's road graph are drawn within this distance of
/// the rider (m) and dropped beyond [`DROP_M`].
pub const NEAR_M: f64 = 1500.0;
pub const DROP_M: f64 = 2000.0;
/// The camera in a tunnel: this far behind the rider along the road, this
/// high above it, looking at a point [`TUNNEL_LOOK_AHEAD_M`] ahead.
pub const TUNNEL_CAM_BEHIND_M: f64 = 4.5;
pub const TUNNEL_CAM_HEIGHT_M: f32 = 2.2;
pub const TUNNEL_LOOK_AHEAD_M: f64 = 10.0;
/// The tunnel camera takes over this far before a tunnel …
pub const ENTER_AHEAD_M: f64 = 15.0;
/// … and hands back this far after it.
pub const LEAVE_AFTER_M: f64 = 12.0;
/// Time constant of the blend between chase and tunnel camera (s).
pub const BLEND_S: f32 = 0.4;
/// Window around the rider that is searched for tunnels (m); a tunnel that
/// reaches beyond it is followed to its end (up to [`MAX_TUNNEL_M`]).
const SCAN_BEHIND_M: f64 = 300.0;
const SCAN_AHEAD_M: f64 = 800.0;
const MAX_TUNNEL_M: f64 = 5000.0;
/// Seconds between two scans (the ground changes when tiles load).
const SCAN_INTERVAL_S: f32 = 0.5;

/// Whether the road centre at `distance` is underground.
pub fn covered(track: &dyn Track, ground: &dyn Fn(f64, f64) -> Option<f64>, distance: f64) -> bool {
    let p = track.sample(distance).position;
    ground(p[0], p[2]).is_some_and(|h| h > p[1] + COVER_M)
}

/// The tunnels (from, to distance, portals included) of `track` around
/// `[from, to]`: underground stretches, merged across short gaps, without
/// short artefacts. A tunnel cut by the window is followed to its end.
pub fn covered_stretches(
    track: &dyn Track,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
    from: f64,
    to: f64,
) -> Vec<(f64, f64)> {
    let (lo, hi) = track.extent().unwrap_or((f64::NEG_INFINITY, f64::INFINITY));
    let clamp = |d: f64| d.clamp(lo, hi);
    // Samples on a fixed grid of distances, so repeated scans around a
    // moving rider find exactly the same stretches.
    let grid = |d: f64| (d / SCAN_STEP_M).round() * SCAN_STEP_M;
    let (mut from, mut to) = (clamp(grid(from)), clamp(grid(to)));
    if from >= to {
        return Vec::new();
    }
    // Follow a tunnel cut by the window to its end.
    let start = from;
    while from > lo && start - from < MAX_TUNNEL_M && covered(track, ground, from) {
        from = clamp(from - SCAN_STEP_M);
    }
    let end = to;
    while to < hi && to - end < MAX_TUNNEL_M && covered(track, ground, to) {
        to = clamp(to + SCAN_STEP_M);
    }
    let n = ((to - from) / SCAN_STEP_M).ceil() as usize;
    let mut runs: Vec<(f64, f64)> = Vec::new();
    for i in 0..=n {
        let d = (from + i as f64 * SCAN_STEP_M).min(to);
        if !covered(track, ground, d) {
            continue;
        }
        match runs.last_mut() {
            Some(last) if d - last.1 <= MERGE_GAP_M => last.1 = d,
            _ => runs.push((d, d)),
        }
    }
    runs.into_iter()
        .filter(|(a, b)| b - a >= MIN_TUNNEL_M)
        .map(|(a, b)| (clamp(a - PORTAL_M), clamp(b + PORTAL_M)))
        .collect()
}

/// Whether the tunnel camera should be on for a rider at `distance`.
pub fn tunnel_camera_wanted(stretches: &[(f64, f64)], distance: f64) -> bool {
    stretches
        .iter()
        .any(|&(a, b)| distance >= a - ENTER_AHEAD_M && distance <= b + LEAVE_AFTER_M)
}

/// How far into a tunnel direct sunlight still reaches (m), past the
/// portal; deeper inside, the hill above shades everything.
pub const SUN_REACH_M: f64 = 25.0;

/// Share of direct sunlight at `distance` along the track (1 outside a
/// tunnel, 0 deeper than [`SUN_REACH_M`] inside, linear between). In the
/// renderer only the tube casts shadows (terrain does not, for speed), so
/// a low sun would otherwise shine through the hillside into the tube onto
/// the rider and the markings, in shadow-map squares at the tube's thin
/// shell (user, 2026-11-13, with the moving sun of spec 2.33).
pub fn daylight_share(stretches: &[(f64, f64)], distance: f64) -> f32 {
    stretches
        .iter()
        .map(|&(a, b)| {
            // The covered stretch starts PORTAL_M inside the tube's ends.
            let depth = (distance - (a + PORTAL_M)).min((b - PORTAL_M) - distance);
            (1.0 - depth / SUN_REACH_M).clamp(0.0, 1.0) as f32
        })
        .fold(1.0, f32::min)
}

/// Eye and look-at point of the camera in a tunnel: on the road (half the
/// rider's lateral offset) behind the rider, inside the tube even in a
/// curve. At the portals the terrain inside the tube is cut away
/// ([`crate::tunnel_cut`]), so the eye stays there too (it used to dive
/// under the hillside, close behind the rider, which still showed the
/// hillside for a few frames and then jumped).
pub fn tunnel_eye(track: &dyn Track, distance: f64, lateral: f64) -> (Vec3, Vec3) {
    let at = |d: f64| to_vec3(track.sample(d).offset_position(lateral * 0.5));
    let eye = at(distance - TUNNEL_CAM_BEHIND_M) + Vec3::Y * TUNNEL_CAM_HEIGHT_M;
    let target = at(distance + TUNNEL_LOOK_AHEAD_M) + Vec3::Y * 1.2;
    (eye, target)
}

/// The camera's eye while it blends into or out of the tunnel camera:
/// `eye` as blended, unless the terrain is in the way – the eye in the
/// hill, or the hill between it and the rider (`rider`, the head) outside
/// the tube's envelope (the tube runs under the terrain: there the ground
/// is above the line legitimately). Then it is pulled in along the road
/// towards the tunnel eye `tunnel_eye` (a quarter at a time, the first
/// clear point), no higher than a metre under the tube's crown, so it
/// never shows the hill from inside or the mound in front of the rider
/// (the Arcalís portal, 2026-11-28).
pub fn envelope_eye(
    eye: Vec3,
    tunnel_eye: Vec3,
    rider: Vec3,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
) -> Vec3 {
    let road = tunnel_eye.y - TUNNEL_CAM_HEIGHT_M;
    let roof = road + ocw_world::tunnels::CROWN_M as f32 - 1.0;
    // In the tube's envelope: near the road axis (the line from the
    // tunnel eye to the rider, a little beyond), under the crown.
    let axis = (tunnel_eye.xz(), rider.xz());
    let in_tube = |q: Vec3| {
        let (a, b) = axis;
        let ab = b - a;
        let t = ((q.xz() - a).dot(ab) / ab.length_squared().max(1e-6)).clamp(-0.5, 1.5);
        (a + ab * t).distance(q.xz()) < 4.0 && q.y < road + ocw_world::tunnels::CROWN_M as f32
    };
    let blocked = |e: Vec3| {
        (0..=8).any(|k| {
            let q = e.lerp(rider, k as f32 / 8.0);
            ground(q.x, q.z).is_some_and(|g| g > q.y - 0.2) && !in_tube(q)
        })
    };
    if !blocked(eye) {
        return eye;
    }
    for t in [0.25f32, 0.5, 0.75] {
        let e = eye.lerp(tunnel_eye, t);
        let e = e.with_y(e.y.min(roof).max(tunnel_eye.y));
        if !blocked(e) {
            return e;
        }
    }
    tunnel_eye
}

/// Moves `blend` (0 chase … 1 tunnel camera) towards `wanted` over
/// [`BLEND_S`].
pub fn smooth_blend(blend: f32, wanted: bool, dt: f32) -> f32 {
    let goal = if wanted { 1.0 } else { 0.0 };
    let k = 1.0 - (-dt / BLEND_S).exp();
    let b = blend + (goal - blend) * k;
    if (b - goal).abs() < 1e-3 { goal } else { b }
}

/// Cross-section of the tube (lateral offset, height above the road) from
/// the left floor edge over the arch to the right floor edge, for a road
/// `width` wide.
pub fn tube_profile(width: f64) -> Vec<[f64; 2]> {
    let half = width / 2.0 + TUBE_SIDE_M;
    // The floor is the road surface riders stand on, 1 mm under a road
    // strip reaching into the portal (no z-fighting).
    let floor = f64::from(crate::ROAD_SURFACE_LIFT_M) - 0.001;
    let mut p = vec![[-half, floor], [-half, TUBE_WALL_M]];
    const ARCH: usize = 8;
    for k in 1..ARCH {
        let a = std::f64::consts::PI * (1.0 - k as f64 / ARCH as f64);
        p.push([
            half * a.cos(),
            TUBE_WALL_M + (TUBE_CROWN_M - TUBE_WALL_M) * a.sin(),
        ]);
    }
    p.push([half, TUBE_WALL_M]);
    p.push([half, floor]);
    p.push([-half, floor]); // the floor closes the ring
    p
}

/// The axis of `track` from `from` to `to` every [`SCAN_STEP_M`] (a
/// route without a package: the tube follows the track).
pub fn track_axis(track: &dyn Track, from: f64, to: f64) -> Vec<crate::tunnel_mesh::AxisPoint> {
    let n = ((to - from) / SCAN_STEP_M).ceil().max(1.0) as usize;
    (0..=n)
        .map(|i| {
            let d = (from + i as f64 * SCAN_STEP_M).min(to);
            let s = track.sample(d);
            let r = s.right();
            crate::tunnel_mesh::AxisPoint {
                s: d - from,
                pos: to_vec3(s.position) + Vec3::Y * crate::ROAD_SURFACE_LIFT_M,
                right: Vec2::new(r[0] as f32, r[1] as f32),
                width: track.road_width_at(d),
                // Unknown: from the width (a route without a package).
                lanes: 0,
            }
        })
        .collect()
}

/// The tube along `track` from `from` to `to` (a bored tunnel over its
/// whole length, with its portals): the meshes of
/// [`crate::tunnel_mesh::tunnel_meshes`].
pub fn tube_meshes(track: &dyn Track, from: f64, to: f64) -> crate::tunnel_mesh::TunnelMeshes {
    let axis = track_axis(track, from, to);
    let len = axis.last().map_or(0.0, |a| a.s);
    let secs = [ocw_world::tunnels::Section {
        from: crate::tunnel_mesh::COLLAR_M,
        to: (len - crate::tunnel_mesh::COLLAR_M).max(crate::tunnel_mesh::COLLAR_M),
        kind: ocw_world::tunnels::SectionKind::Bored,
    }];
    let seed = (from * 10.0).round() as u64;
    crate::tunnel_mesh::tunnel_meshes(&axis, &secs, seed)
}

/// The tunnels as drawn before 2026-11-28 (a dark tube along the
/// track's covered stretches, the package's tunnels not used), for before
/// / after pictures: `OCW_TUNNELS=legacy` (read once).
pub fn legacy_mode() -> bool {
    static LEGACY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *LEGACY.get_or_init(|| std::env::var("OCW_TUNNELS").is_ok_and(|v| v == "legacy"))
}

/// The tube as drawn before 2026-11-28 (unlit vertex colours: concrete
/// walls, a darker vault with a strip of lamps along the crown, dark
/// asphalt), only for [`legacy_mode`].
pub fn legacy_tube_mesh(track: &dyn Track, from: f64, to: f64) -> Mesh {
    let n = ((to - from) / SCAN_STEP_M).ceil().max(1.0) as usize;
    // Unlit colours (sunlight and tree shadows would reach through the
    // hill): concrete walls, a darker vault with a strip of lamps along
    // the crown, a dark asphalt floor.
    let wall = [0.30, 0.29, 0.27, 1.0];
    let vault = [0.20, 0.19, 0.18, 1.0];
    let lamps = [0.95, 0.85, 0.55, 1.0];
    let floor = [0.09, 0.09, 0.10, 1.0];
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut colors = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let ring = |d: f64| -> Vec<Vec3> {
        let s = track.sample(d);
        tube_profile(track.road_width_at(d))
            .iter()
            .map(|&[l, h]| to_vec3(s.offset_position(l)) + Vec3::Y * h as f32)
            .collect()
    };
    let mut prev = ring(from);
    for i in 1..=n {
        let d = (from + i as f64 * SCAN_STEP_M).min(to);
        let next = ring(d);
        let segments = prev.len() - 1;
        for k in 0..segments {
            let (a, b, c, e) = (prev[k], prev[k + 1], next[k], next[k + 1]);
            // Inward normal: the ring runs over the top from left to right
            // (b after a), the next ring is ahead (c), so (c - a) × (b - a)
            // points into the tube.
            let normal = (c - a).cross(b - a).normalize_or_zero();
            let base = positions.len() as u32;
            for v in [a, b, c, e] {
                positions.push(v.to_array());
                normals.push(normal.to_array());
                colors.push(match k {
                    _ if k == segments - 1 => floor,
                    0 => wall,
                    _ if k == segments - 2 => wall,
                    _ if k == segments / 2 - 1 || k == segments / 2 => lamps,
                    _ => vault,
                });
            }
            indices.extend([base, base + 1, base + 2, base + 1, base + 3, base + 2]);
        }
        prev = next;
    }
    let mut mesh = Mesh::new(
        bevy::mesh::PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(bevy::mesh::Indices::U32(indices));
    mesh
}

/// One tunnel of the package's road graph near the rider: its axis
/// samples (home metres), sections and entities.
struct Structure {
    samples: Vec<ocw_world::tunnels::AxisSample>,
    sections: Vec<ocw_world::tunnels::Section>,
    mouths: Vec<ocw_world::tunnels::mouth::Mouth>,
    entities: Vec<Entity>,
    earth: Vec<EarthPiece>,
    /// Where its lamps light the riders.
    lamps: Vec<crate::tunnel_lamps::Piece>,
}

/// The earth over a tunnel's ends ([`crate::portal_earth`]) in one tile:
/// drawn with the tile's own terrain material, so as soon as the tile is
/// there, and again with the new one when the tile is built again.
struct EarthPiece {
    tile: crate::package::TileId,
    mesh: Handle<Mesh>,
    drawn: Option<(Entity, AssetId<crate::ground::TerrainMaterial>)>,
}

impl EarthPiece {
    fn update(&mut self, commands: &mut Commands, tiles: &crate::package::TileStreamer) {
        let Some(material) = tiles.terrain.get(&self.tile) else {
            return;
        };
        match &mut self.drawn {
            Some((_, id)) if *id == material.id() => {}
            Some((e, id)) => {
                commands
                    .entity(*e)
                    .try_insert(MeshMaterial3d(material.clone()));
                *id = material.id();
            }
            None => {
                let e = commands
                    .spawn((
                        SceneEntity,
                        Mesh3d(self.mesh.clone()),
                        MeshMaterial3d(material.clone()),
                    ))
                    .id();
                self.drawn = Some((e, material.id()));
            }
        }
    }
}

impl Structure {
    /// Every entity of it.
    fn all(&self) -> impl Iterator<Item = Entity> + '_ {
        self.entities
            .iter()
            .copied()
            .chain(self.earth.iter().filter_map(|p| p.drawn.map(|d| d.0)))
    }
}

/// A tunnel of a package's road graph as both apps draw it (and the checks
/// measure it): its axis over the package's ground, its sections and its
/// mouths.
#[derive(Debug, Clone)]
pub struct PackageTunnel {
    pub samples: Vec<ocw_world::tunnels::AxisSample>,
    pub sections: Vec<ocw_world::tunnels::Section>,
    pub mouths: Vec<ocw_world::tunnels::mouth::Mouth>,
    /// The tunnels it goes on as at its start and its end: their direction
    /// there (along this one).
    pub joins: [Option<[f64; 2]>; 2],
    pub width: f64,
    pub lanes: u8,
    /// The package draws the open and gallery stretches' road as strips
    /// (stored sections, `ocw_world::tunnels::surface_strips`).
    pub roads_drawn: bool,
    /// The clear rooms of the ways beside it, that nothing of it stands in
    /// ([`crate::tunnel_clear`]).
    pub rooms: crate::tunnel_clear::Rooms,
}

#[cfg(test)]
thread_local! {
    /// Draws every tunnel as if it were alone, as before 2026-12-29: what the
    /// gates have to find.
    pub(crate) static AS_IF_ALONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The corner between two samples of an axis where the road turns more than
/// 20 and at most 120 degrees between them, its cross-section along the
/// middle of the turn.
fn corner(
    a: &ocw_world::tunnels::AxisSample,
    b: &ocw_world::tunnels::AxisSample,
    at: &crate::tunnel_mesh::AxisPoint,
) -> Option<crate::tunnel_mesh::AxisPoint> {
    let (u, v) = (a.dir, b.dir);
    let cos = u[0] * v[0] + u[1] * v[1];
    if !(-0.5..0.94).contains(&cos) {
        return None;
    }
    // Where the line on from `a` meets the line back from `b`.
    let sin = u[0] * v[1] - u[1] * v[0];
    let d = [b.p[0] - a.p[0], b.p[1] - a.p[1]];
    let on = (d[0] * v[1] - d[1] * v[0]) / sin;
    let back = (d[1] * u[0] - d[0] * u[1]) / sin;
    let len = b.s - a.s;
    if on < 0.05 || back < 0.05 || (on + back - len).abs() > 0.05 {
        return None;
    }
    let right = |d: [f64; 2]| Vec2::new(-d[1] as f32, d[0] as f32);
    let mid = (right(u) + right(v)).normalize_or_zero();
    let y = (a.road_y + (b.road_y - a.road_y) * on / len) as f32;
    Some(crate::tunnel_mesh::AxisPoint {
        s: a.s + on,
        pos: Vec3::new(
            (a.p[0] + u[0] * on) as f32,
            y + crate::ROAD_SURFACE_LIFT_M,
            (a.p[1] + u[1] * on) as f32,
        ),
        right: mid / mid.dot(right(u)),
        ..*at
    })
}

/// Whether a tunnel's ends (its axis' first and last sample) are mouths;
/// else it goes on in the next edge, and its lamps with it.
fn open_ends(
    mouths: &[ocw_world::tunnels::mouth::Mouth],
    samples: &[ocw_world::tunnels::AxisSample],
) -> [bool; 2] {
    let (Some(a), Some(b)) = (samples.first(), samples.last()) else {
        return [true; 2];
    };
    [(-1.0, a.s), (1.0, b.s)].map(|(out, end)| {
        mouths
            .iter()
            .any(|m| m.out == out && (m.s - end).abs() < 1.0)
    })
}

impl PackageTunnel {
    /// Tunnel edge `i` of `pkg`'s graph `g`, going on as `next`
    /// ([`ocw_world::tunnels::mouth::goes_on`]). `None` until all the
    /// terrain along it is loaded.
    pub fn of(
        pkg: &ocw_world::WorldPackage,
        g: &ocw_world::graph::RoadGraph,
        i: u32,
        next: [Option<ocw_world::tunnels::mouth::Next>; 2],
    ) -> Option<Self> {
        let nearby = crate::tunnel_clear::Nearby::new(pkg, g, &[(i, next)].into());
        Self::beside(pkg, g, &nearby, i, next)
    }

    /// [`Self::of`] for one of many: with what lies beside all of them.
    pub fn beside(
        pkg: &ocw_world::WorldPackage,
        g: &ocw_world::graph::RoadGraph,
        nearby: &crate::tunnel_clear::Nearby<'_>,
        i: u32,
        next: [Option<ocw_world::tunnels::mouth::Next>; 2],
    ) -> Option<Self> {
        use ocw_world::tunnels as tn;
        let e = &g.edges[i as usize];
        let ground = |x: f64, z: f64| pkg.surface_height(x, z);
        let samples = tn::probe(e, &ground);
        // Only with all its terrain loaded (tried again on the next
        // scan): a tile not streamed in yet leaves gaps.
        let expected = (e.length_m() / tn::STEP_M).ceil().max(1.0) as usize + 1;
        if samples.len() < expected || samples.len() < 2 {
            return None;
        }
        let stored = pkg.look.tunnels.as_ref();
        // As the world builder decided them (section TUNL), else from the
        // terrain.
        let sections = tn::TunnelSections::sections_of(stored, e, &samples);
        let mut mouths = tn::mouth::mouths(g, e, &sections, next, stored, &ground);
        tn::mouth::find_others(g, i, next, &mut mouths);
        let joins = [0, 1].map(|end| {
            let n = next[end]?;
            let o = &g.edges[n.edge as usize];
            if !o.tunnel {
                return None;
            }
            let at = if n.at_start { 0.0 } else { o.length_m() };
            let (_, d) = tn::point_dir(&o.points, at);
            // Along this edge: at its start the other one ends.
            let along = n.at_start == (end == 1);
            Some(if along { d } else { [-d[0], -d[1]] })
        });
        // Lamps over each lane: the edge's OSM lanes (section TRFC), else
        // the class default the road dress uses.
        let tagged = pkg
            .traffic
            .as_ref()
            .and_then(|t| t.get(e.id))
            .map(|r| if r.single_track { [1, 0] } else { r.lanes });
        Some(Self {
            samples,
            sections,
            mouths,
            joins,
            width: e.width_m,
            lanes: tn::lamp_lanes(e.class, e.width_m, tagged),
            roads_drawn: stored.is_some_and(|t| t.edges.contains_key(&e.id.0)),
            rooms: crate::tunnel_clear::rooms(nearby, i, next),
        })
    }

    /// Moved by a rigid frame (package metres to home metres).
    pub fn framed(mut self, f: &ocw_world::world_set::Frame) -> Self {
        for x in self
            .samples
            .iter_mut()
            .chain(self.mouths.iter_mut().flat_map(|m| m.road.iter_mut()))
        {
            x.p = f.apply(x.p);
            x.dir = f.turn(x.dir);
        }
        let others = self.mouths.iter_mut().flat_map(|m| m.others.iter_mut());
        for x in others.flatten() {
            x.0 = f.apply(x.0);
        }
        self.joins = self.joins.map(|d| d.map(|d| f.turn(d)));
        self.rooms = self.rooms.framed(f);
        self
    }

    /// Its axis. Where it goes on as another tunnel its end is cut along
    /// the middle of the bend between the two, so their linings meet.
    pub fn axis(&self) -> Vec<crate::tunnel_mesh::AxisPoint> {
        let mut axis: Vec<_> = self
            .samples
            .iter()
            .map(|x| {
                crate::tunnel_mesh::AxisPoint::from_sample(
                    x,
                    self.width,
                    self.lanes,
                    crate::ROAD_SURFACE_LIFT_M,
                )
            })
            .collect();
        let last = axis.len().saturating_sub(1);
        for (i, join) in [(0, self.joins[0]), (last, self.joins[1])] {
            let (Some(d), Some(p)) = (join, axis.get_mut(i)) else {
                continue;
            };
            let other = Vec2::new(-d[1] as f32, d[0] as f32);
            let mid = (p.right + other).normalize_or_zero();
            let cos = mid.dot(p.right);
            if cos > 0.7 {
                p.right = mid / cos;
            }
        }
        // At a sharp corner the lining goes round it with a mitre: from one
        // sample to the next its outer wall cut across the lane (Andorra,
        // way 308706383).
        for i in (1..self.samples.len()).rev() {
            if let Some(corner) = corner(&self.samples[i - 1], &self.samples[i], &axis[i - 1]) {
                axis.insert(i, corner);
            }
        }
        axis
    }

    /// Its meshes, cut out of the clear rooms of the ways beside it: a
    /// tunnel that splits is one cave, and no frame stands on the lane of
    /// the other one.
    pub fn meshes(&self, seed: u64) -> crate::tunnel_mesh::TunnelMeshes {
        use crate::tunnel_clear::{Cutter, HUNG_M, Keep};
        let (mut out, mut frames) = self.parts(seed);
        let alone = self.rooms.is_empty();
        #[cfg(test)]
        let alone = alone || AS_IF_ALONE.get();
        if alone {
            frames.into_iter().for_each(|f| out.lit.append(f.mesh));
            return out;
        }
        let own = self.carriageway();
        let lanes = self.rooms.roads();
        let strips = Cutter::new(&self.rooms.own, 0.0);
        let (cut, hung) = (self.rooms.cutter(0.0), self.rooms.cutter(HUNG_M));
        let framed = frames.iter_mut().map(|f| &mut f.mesh);
        for m in [&mut out.tube, &mut out.lit].into_iter().chain(framed) {
            cut.cut_mesh(m, Some(&strips), &|t| match own.is_floor(t) {
                true => Keep::Floor {
                    lanes: &lanes,
                    own: &own.over,
                    strips: &strips,
                },
                false => Keep::Nothing,
            });
        }
        (frames.into_iter()).for_each(|f| out.lit.append(f.standing()));
        // The holes that roads close over it cut into its roof.
        let lids = self.rooms.lids(&self.samples, &self.sections);
        if !lids.is_empty() {
            let mut m = crate::tunnel_mesh::concrete_faces(&lids);
            own.clear.cut_mesh(&mut m, None, &|_| Keep::Nothing);
            cut.cut_mesh(&mut m, None, &|_| Keep::Nothing);
            out.lit.append(m);
        }
        for m in [&mut out.fittings, &mut out.glow] {
            hung.cut_mesh(m, None, &|_| Keep::Nothing);
        }
        for cave in &self.rooms.caves {
            out.tube.append(cave.mesh(&self.rooms.halls));
        }
        out
    }

    /// The road its floor carries.
    pub(crate) fn carriageway(&self) -> crate::tunnel_clear::OwnRoad {
        crate::tunnel_clear::OwnRoad::of(self)
    }

    /// Its meshes as if it were alone.
    #[cfg(test)]
    pub(crate) fn whole_meshes(&self, seed: u64) -> crate::tunnel_mesh::TunnelMeshes {
        let (mut out, frames) = self.parts(seed);
        frames.into_iter().for_each(|f| out.lit.append(f.mesh));
        out
    }

    #[cfg(test)]
    pub(crate) fn frames(&self) -> Vec<crate::tunnel_mesh::Frame> {
        self.parts(0).1
    }

    /// … and its portals' frames.
    fn parts(
        &self,
        seed: u64,
    ) -> (
        crate::tunnel_mesh::TunnelMeshes,
        Vec<crate::tunnel_mesh::Frame>,
    ) {
        crate::tunnel_mesh::tunnel_parts(
            &self.axis(),
            &self.sections,
            seed,
            &self.mouths,
            &self.samples,
            self.roads_drawn,
        )
    }
}

/// The materials of tunnels (one set for all).
#[derive(Clone)]
struct TunnelMaterials {
    /// The old tube's vertex colours ([`legacy_mode`]).
    legacy: Handle<StandardMaterial>,
    tube: Handle<StandardMaterial>,
    fittings: Handle<StandardMaterial>,
    glow: Handle<StandardMaterial>,
    /// The parts in daylight ([`crate::tunnel_material`]).
    lit: Handle<TunnelLitMaterial>,
}

impl TunnelMaterials {
    fn new(
        materials: &mut Assets<StandardMaterial>,
        lit: &mut Assets<TunnelLitMaterial>,
        images: &mut Assets<Image>,
    ) -> Self {
        let tex = images.add(crate::tunnel_mesh::tunnel_image());
        Self {
            legacy: materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                cull_mode: None,
                double_sided: true,
                ..default()
            }),
            // Unlit (sunlight and tree shadows would reach through the
            // hill): the lamps' light is baked into the vertex colours.
            tube: materials.add(StandardMaterial {
                base_color: Color::WHITE,
                base_color_texture: Some(tex.clone()),
                unlit: true,
                cull_mode: None,
                double_sided: true,
                ..default()
            }),
            fittings: materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                cull_mode: None,
                double_sided: true,
                ..default()
            }),
            // Lamps, signs and reflectors: brighter than white, so they
            // bloom where the camera has bloom.
            glow: materials.add(StandardMaterial {
                base_color: Color::LinearRgba(LinearRgba::rgb(2.6, 2.4, 2.1)),
                unlit: true,
                cull_mode: None,
                double_sided: true,
                ..default()
            }),
            lit: lit.add(crate::tunnel_material::tunnel_lit_material(Some(tex))),
        }
    }
}

fn spawn_meshes(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    mats: &TunnelMaterials,
    m: crate::tunnel_mesh::TunnelMeshes,
) -> Vec<Entity> {
    let mut out = Vec::new();
    for (arrays, mat) in [
        (m.tube, &mats.tube),
        (m.fittings, &mats.fittings),
        (m.glow, &mats.glow),
    ] {
        if arrays.indices.is_empty() {
            continue;
        }
        out.push(
            commands
                .spawn((
                    SceneEntity,
                    Mesh3d(meshes.add(arrays.mesh())),
                    MeshMaterial3d(mat.clone()),
                ))
                .id(),
        );
    }
    if !m.lit.indices.is_empty() {
        out.push(
            commands
                .spawn((
                    SceneEntity,
                    Mesh3d(meshes.add(m.lit.mesh())),
                    MeshMaterial3d(mats.lit.clone()),
                ))
                .id(),
        );
    }
    out
}

/// The tunnels around the local rider and their tube entities.
#[derive(Resource, Default)]
pub struct Tunnels {
    /// Tunnels (from, to distance) on the local rider's track near the rider.
    pub stretches: Vec<(f64, f64)>,
    /// Their tubes as cut into the terrain near the rider (the portals).
    pub cut: crate::tunnel_cut::TunnelCut,
    /// Gallery stretches (from, to distance) on the local rider's track:
    /// the tunnel camera there too (the sun still comes in).
    pub galleries: Vec<(f64, f64)>,
    /// Spawned tubes by their end points (rounded to 0.1 m).
    tubes: HashMap<[i64; 4], Vec<Entity>>,
    /// The package's tunnels near the rider by (member, edge).
    structures: HashMap<(usize, usize), Structure>,
    /// The terrain cut out of the openings of ways passing under other
    /// roads ([`crate::passages`]), by (member, tile), in home metres.
    openings: HashMap<(usize, ocw_world::TileKey), Vec<crate::tunnel_cut::CutPiece>>,
    materials: Option<TunnelMaterials>,
    /// The tunnel lamps' light on the rider ([`TUNNEL_LIGHT_LM`]).
    light: Option<Entity>,
    since_scan: f32,
    scanned_at: Option<f64>,
}

impl Tunnels {
    /// The drawn world rebased by `f` (spec 4.7.5 E3 part 2): the cut
    /// moves at once (the tubes move with every root entity), and the
    /// next scan makes the tunnels near the rider again in the new metres
    /// (the old ones go in the same frame).
    pub fn rebased(&mut self, f: &ocw_world::world_set::Frame) {
        self.cut = self.cut.moved(f);
        for p in self.structures.values_mut().flat_map(|s| &mut s.lamps) {
            p.ends = p.ends.map(|e| {
                let [x, z] = f.apply([f64::from(e.x), f64::from(e.z)]);
                Vec3::new(x as f32, e.y, z as f32)
            });
        }
        self.openings.clear();
        self.scanned_at = None;
    }

    /// Forgets everything (a ride switch despawns the tubes with the scene).
    pub fn reset(&mut self) {
        let materials = self.materials.take();
        *self = Self::default();
        self.materials = materials;
    }

    /// Where the tunnel camera is wanted: the tunnels and the galleries.
    pub fn camera_stretches(&self) -> Vec<(f64, f64)> {
        let mut v = self.stretches.clone();
        v.extend(self.galleries.iter().copied());
        v
    }

    /// Where the lamps of the tunnels nearest to `at` light the riders, for
    /// the shaders.
    pub fn lamp_light(&self, at: Vec3) -> [Vec4; crate::tunnel_lamps::VECTORS] {
        let all = self
            .structures
            .values()
            .flat_map(|s| s.lamps.iter().copied());
        crate::tunnel_lamps::vectors(all, at)
    }

    /// The package tunnels drawn near the rider (tests, logs).
    pub fn structure_count(&self) -> usize {
        self.structures.len()
    }
}

pub struct TunnelPlugin;

impl Plugin for TunnelPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(crate::tunnel_material::plugin)
            .init_resource::<Tunnels>()
            .add_systems(Update, (update_tunnels, place_tunnel_light).chain());
    }
}

/// The tunnel lamps light the riders (they are lit like the rest of the
/// world, and at night the sun and sky are gone): one point light over
/// the local rider, fading in with the tunnel ([`daylight_share`]), no
/// shadows (lm).
pub const TUNNEL_LIGHT_LM: f32 = 9_000.0;

#[derive(Component)]
struct TunnelLight;

fn place_tunnel_light(
    mut commands: Commands,
    view: Res<RideView>,
    mut tunnels: ResMut<Tunnels>,
    mut lights: Query<(&mut PointLight, &mut Transform), With<TunnelLight>>,
) {
    let Some(local) = view.local() else {
        return;
    };
    let d = local.state.distance;
    let inside = 1.0 - daylight_share(&tunnels.stretches, d);
    let entity = match tunnels.light {
        Some(e) if lights.get(e).is_ok() => e,
        _ => {
            if inside <= 0.0 {
                return;
            }
            let e = commands
                .spawn((
                    SceneEntity,
                    TunnelLight,
                    PointLight {
                        color: Color::linear_rgb(1.0, 0.9, 0.75),
                        intensity: 0.0,
                        range: 30.0,
                        radius: 0.3,
                        shadow_maps_enabled: false,
                        ..default()
                    },
                    Transform::default(),
                ))
                .id();
            tunnels.light = Some(e);
            return;
        }
    };
    if let Ok((mut light, mut tf)) = lights.get_mut(entity) {
        let track = view.track(local.id);
        let p = track.sample(d + 2.0).position;
        tf.translation = to_vec3(p) + Vec3::Y * (TUBE_WALL_M as f32 + 0.5);
        light.intensity = TUNNEL_LIGHT_LM * inside;
    }
}

fn tube_key(track: &dyn Track, (a, b): (f64, f64)) -> [i64; 4] {
    let (p, q) = (track.sample(a).position, track.sample(b).position);
    [p[0], p[2], q[0], q[2]].map(|v| (v * 10.0).round() as i64)
}

/// A package tunnel near the rider: (member, edge index), the tunnel in
/// home metres and the roads crossing over its open stretches (home
/// metres): decks.
type NearTunnel = (
    (usize, usize),
    PackageTunnel,
    Vec<ocw_world::tunnels::OverCrossing>,
    crate::portal_earth::Earth,
);

/// The package's tunnels near `at` (home metres) that `have` lacks: those
/// with all their terrain loaded.
fn package_tunnels_near(
    set: &ocw_world::WorldSet,
    at: [f64; 2],
    radius: f64,
    have: &HashMap<(usize, usize), Structure>,
) -> Vec<NearTunnel> {
    let mut out = Vec::new();
    for (mi, m) in set.members().iter().enumerate() {
        let Some(pkg) = m.package() else {
            continue;
        };
        let Some(g) = pkg.graph.as_ref() else {
            continue;
        };
        let local = m.frame.invert(at);
        let near: Vec<u32> = g
            .edges
            .iter()
            .enumerate()
            .filter(|(ei, e)| {
                e.tunnel
                    && !have.contains_key(&(mi, *ei))
                    && e.points
                        .iter()
                        .any(|p| (p[0] - local[0]).hypot(p[1] - local[1]) < radius)
            })
            .map(|(ei, _)| ei as u32)
            .collect();
        if near.is_empty() {
            continue;
        }
        let mut junctions = None;
        let near = ocw_world::tunnels::mouth::goes_on(g, &near);
        let nearby = crate::tunnel_clear::Nearby::new(pkg, g, &near);
        for (ei, next) in near {
            let Some(t) = PackageTunnel::beside(pkg, g, &nearby, ei, next) else {
                continue;
            };
            // Roads crossing over its open stretches: with stored sections
            // the tiles' road meshes have the opening (`crate::passages`).
            let decks = if t.roads_drawn {
                Vec::new()
            } else {
                ocw_world::tunnels::over_crossings(g, &g.edges[ei as usize], &t.sections)
                    .into_iter()
                    .map(|mut c| {
                        let p = m.frame.apply(c.p);
                        let q = m.frame.apply([c.p[0] + c.dir[0], c.p[1] + c.dir[1]]);
                        c.p = p;
                        c.dir = [q[0] - p[0], q[1] - p[1]];
                        c
                    })
                    .collect()
            };
            let pj = junctions.get_or_insert_with(|| crate::junction_mesh::package_junctions(pkg));
            let earth = crate::portal_earth::earth(pkg, pj.as_deref(), ei, &t);
            out.push(((mi, ei as usize), t.framed(&m.frame), decks, earth));
        }
    }
    out
}

/// Keeps `have` the terrain cuts of the openings ([`crate::passages::cuts`])
/// of the tile at `at` (home metres) and the eight around it, of every
/// package there; each tile's made once, as soon as it is loaded.
fn openings_near(
    set: &ocw_world::WorldSet,
    at: [f64; 2],
    have: &mut HashMap<(usize, ocw_world::TileKey), Vec<crate::tunnel_cut::CutPiece>>,
) {
    use ocw_world::TileKey;
    let mut near = std::collections::HashSet::new();
    for (mi, m) in set.members().iter().enumerate() {
        let Some(pkg) = m.package() else {
            continue;
        };
        let here = TileKey::containing(m.frame.invert(at), f64::from(pkg.tile_size_m));
        let mut junctions = None;
        for dx in -1..=1 {
            for dz in -1..=1 {
                let key = TileKey {
                    x: here.x + dx,
                    z: here.z + dz,
                };
                if !pkg.tiles.contains_key(&key) {
                    continue;
                }
                near.insert((mi, key));
                if have.contains_key(&(mi, key)) {
                    continue;
                }
                let pj = junctions
                    .get_or_insert_with(|| crate::junction_mesh::package_junctions(pkg))
                    .as_deref();
                let ground = |x: f64, z: f64| pkg.surface_height(x, z);
                let cuts = pj
                    .and_then(|pj| crate::passages::TilePassages::of_tile(pkg, pj, key))
                    .map_or_else(Vec::new, |t| crate::passages::cuts(&t, &ground))
                    .into_iter()
                    .map(|c| c.framed(&m.frame))
                    .collect();
                have.insert((mi, key), cuts);
            }
        }
    }
    have.retain(|k, _| near.contains(k));
}

/// Whether a structure is still within `radius` of `at`.
fn structure_near(st: &Structure, at: [f64; 2], radius: f64) -> bool {
    st.samples
        .iter()
        .any(|x| (x.p[0] - at[0]).hypot(x.p[1] - at[1]) < radius)
}

/// The kind of a structure at its sample `x`.
fn kind_at(st: &Structure, s: f64) -> ocw_world::tunnels::SectionKind {
    st.sections
        .iter()
        .find(|k| s >= k.from - 1e-6 && s <= k.to + 1e-6)
        .map_or(ocw_world::tunnels::SectionKind::Open, |k| k.kind)
}

/// The gallery stretches (from, to distance) of `track` between `from`
/// and `to`: where the road runs under a gallery's roof.
fn gallery_stretches(
    track: &dyn Track,
    structures: &HashMap<(usize, usize), Structure>,
    from: f64,
    to: f64,
) -> Vec<(f64, f64)> {
    use ocw_world::tunnels::SectionKind;
    let galleries: Vec<&ocw_world::tunnels::AxisSample> = structures
        .values()
        .flat_map(|st| {
            st.samples
                .iter()
                .filter(|x| matches!(kind_at(st, x.s), SectionKind::Gallery { .. }))
        })
        .collect();
    if galleries.is_empty() {
        return Vec::new();
    }
    let (lo, hi) = track.extent().unwrap_or((from, to));
    let (from, to) = (from.max(lo), to.min(hi));
    let mut runs: Vec<(f64, f64)> = Vec::new();
    let mut d = (from / SCAN_STEP_M).round() * SCAN_STEP_M;
    while d <= to {
        let p = track.sample(d).position;
        let under = galleries.iter().any(|x| {
            let (dx, dz) = (p[0] - x.p[0], p[2] - x.p[1]);
            dx.hypot(dz) <= x.half.max(SCAN_STEP_M) && (p[1] - x.road_y).abs() < 3.0
        });
        if under {
            match runs.last_mut() {
                Some(r) if d - r.1 <= 3.0 * SCAN_STEP_M => r.1 = d,
                _ => runs.push((d, d)),
            }
        }
        d += SCAN_STEP_M;
    }
    runs
}

#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn update_tunnels(
    mut commands: Commands,
    view: Res<RideView>,
    ground: Option<Res<Ground>>,
    package: Option<Res<crate::package::PackageWorld>>,
    time: Res<Time>,
    mut tunnels: ResMut<Tunnels>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut lit: ResMut<Assets<TunnelLitMaterial>>,
    mut images: ResMut<Assets<Image>>,
    tiles: Option<Res<crate::package::TileStreamer>>,
) {
    let Some(local) = view.local() else {
        return;
    };
    let d = local.state.distance;
    tunnels.since_scan += time.delta_secs();
    let jumped = tunnels.scanned_at.is_none_or(|s| (s - d).abs() > 50.0);
    let ground_changed = ground.as_ref().is_some_and(|g| g.is_changed());
    if !jumped && !ground_changed && tunnels.since_scan < SCAN_INTERVAL_S {
        return;
    }
    tunnels.since_scan = 0.0;
    tunnels.scanned_at = Some(d);
    let track = view.track(local.id);
    let stretches = match &ground {
        Some(g) => covered_stretches(
            track,
            &|x, z| (g.0)(x, z),
            d - SCAN_BEHIND_M,
            d + SCAN_AHEAD_M,
        ),
        None => Vec::new(),
    };
    let mats = tunnels
        .materials
        .get_or_insert_with(|| TunnelMaterials::new(&mut materials, &mut lit, &mut images))
        .clone();
    let here = track.sample(d).position;
    let here2 = [here[0], here[2]];
    // With a package the tunnels of its road graph are drawn as what they
    // are in the terrain (tube, gallery, open road); without one, a tube
    // along the track's covered stretches.
    let pieces = if let Some(pkg) = package.as_ref().filter(|_| !legacy_mode()) {
        let tunnels = &mut *tunnels;
        tunnels.structures.retain(|_, st| {
            let keep = structure_near(st, here2, DROP_M);
            if !keep {
                for e in st.all() {
                    commands.entity(e).try_despawn();
                }
            }
            keep
        });
        for (key, tunnel, decks, earth) in
            package_tunnels_near(&pkg.set, here2, NEAR_M, &tunnels.structures)
        {
            let width = tunnel.width;
            let seed = (key.0 as u64) << 32 | key.1 as u64;
            let mut m = tunnel.meshes(seed);
            let PackageTunnel {
                samples,
                sections,
                mouths,
                ..
            } = tunnel;
            for c in &decks {
                let i = samples
                    .partition_point(|x| x.s < c.s)
                    .min(samples.len() - 1);
                let road_dir = Vec2::new(samples[i].dir[0] as f32, samples[i].dir[1] as f32);
                crate::tunnel_mesh::crossing_deck(
                    &mut m.lit,
                    Vec3::new(c.p[0] as f32, c.y as f32, c.p[1] as f32),
                    Vec2::new(c.dir[0] as f32, c.dir[1] as f32),
                    c.width as f32,
                    c.road_y as f32,
                    road_dir,
                    width as f32,
                );
            }
            let member = pkg.set.members().get(key.0);
            let (by_tile, face) = match member.and_then(|x| Some((x, x.package()?))) {
                Some((x, p)) => {
                    let framed = |mut a: crate::package::MeshArrays| {
                        for v in &mut a.positions {
                            let q = x.frame.apply([f64::from(v[0]), f64::from(v[2])]);
                            (v[0], v[2]) = (q[0] as f32, q[1] as f32);
                        }
                        for v in &mut a.normals {
                            let q = x.frame.turn([f64::from(v[0]), f64::from(v[2])]);
                            (v[0], v[2]) = (q[0] as f32, q[1] as f32);
                        }
                        a
                    };
                    let parts: Vec<_> = earth
                        .by_tile(f64::from(p.tile_size_m))
                        .into_iter()
                        .map(|(k, a)| (k, framed(a)))
                        .collect();
                    (parts, framed(earth.face))
                }
                None => Default::default(),
            };
            m.lit.append(face);
            let earth = by_tile
                .into_iter()
                .map(|(tile, mut a)| {
                    // (As the tiles' own terrain: one pipeline.)
                    a.drop_white();
                    EarthPiece {
                        tile: (key.0, tile),
                        mesh: meshes.add(a.mesh()),
                        drawn: None,
                    }
                })
                .collect();
            let entities = spawn_meshes(&mut commands, &mut meshes, &mats, m);
            let lamps =
                crate::tunnel_lamps::pieces(&samples, &sections, open_ends(&mouths, &samples));
            tunnels.structures.insert(
                key,
                Structure {
                    samples,
                    sections,
                    mouths,
                    entities,
                    earth,
                    lamps,
                },
            );
        }
        if let Some(tiles) = tiles.as_deref() {
            for p in tunnels.structures.values_mut().flat_map(|s| &mut s.earth) {
                p.update(&mut commands, tiles);
            }
        }
        // The old tubes along the track are not needed.
        for (_, es) in tunnels.tubes.drain() {
            for e in es {
                commands.entity(e).try_despawn();
            }
        }
        tunnels.galleries = gallery_stretches(
            track,
            &tunnels.structures,
            d - SCAN_BEHIND_M,
            d + SCAN_AHEAD_M,
        );
        openings_near(&pkg.set, here2, &mut tunnels.openings);
        match &ground {
            Some(g) => crate::tunnel_cut::nearest_pieces(
                crate::tunnel_cut::structure_cut_pieces(
                    tunnels.structures.values().map(|st| {
                        (
                            st.samples.as_slice(),
                            st.sections.as_slice(),
                            st.mouths.as_slice(),
                        )
                    }),
                    &|x, z| (g.0)(x, z),
                    here2,
                )
                .into_iter()
                .chain(tunnels.openings.values().flatten().copied()),
                here2,
            ),
            None => Vec::new(),
        }
    } else {
        let wanted: HashMap<[i64; 4], (f64, f64)> =
            stretches.iter().map(|&s| (tube_key(track, s), s)).collect();
        tunnels.tubes.retain(|key, es| {
            let keep = wanted.contains_key(key);
            if !keep {
                for e in es.iter() {
                    commands.entity(*e).try_despawn();
                }
            }
            keep
        });
        for (key, (a, b)) in wanted {
            if tunnels.tubes.contains_key(&key) {
                continue;
            }
            let es = if legacy_mode() {
                let mat = mats.legacy.clone();
                vec![
                    commands
                        .spawn((
                            SceneEntity,
                            Mesh3d(meshes.add(legacy_tube_mesh(track, a, b))),
                            MeshMaterial3d(mat),
                        ))
                        .id(),
                ]
            } else {
                spawn_meshes(&mut commands, &mut meshes, &mats, tube_meshes(track, a, b))
            };
            tunnels.tubes.insert(key, es);
        }
        match &ground {
            Some(g) => crate::tunnel_cut::cut_pieces(track, &|x, z| (g.0)(x, z), &stretches, d),
            None => Vec::new(),
        }
    };
    let cut = crate::tunnel_cut::TunnelCut::new(&pieces);
    if cut != tunnels.cut {
        tunnels.cut = cut;
    }
    if stretches != tunnels.stretches {
        info!(
            "tunnels near the rider (km): {:?}; package tunnels drawn: {}",
            stretches
                .iter()
                .map(|(a, b)| format!("{:.3}-{:.3}", a / 1000.0, b / 1000.0))
                .collect::<Vec<_>>(),
            tunnels.structures.len()
        );
    }
    tunnels.stretches = stretches;
}

/// The tunnels' part of an app, for a test that has the rest.
#[cfg(test)]
pub(crate) fn test_app(app: &mut App) {
    app.init_resource::<Tunnels>()
        .init_asset::<TunnelLitMaterial>()
        .add_systems(Update, update_tunnels);
}

/// Looks for tunnels again in the next frame.
#[cfg(test)]
pub(crate) fn scan_again(app: &mut App) {
    app.world_mut().resource_mut::<Tunnels>().scanned_at = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::Route;

    /// A straight 2 km road along +x at 100 m.
    fn road() -> Route {
        let pts = (0..=400)
            .map(|i| [f64::from(i) * 5.0, 100.0, 0.0])
            .collect();
        Route::from_points("flat", "Flat", pts, false, 6.0).unwrap()
    }

    /// A hill over x 800 … 1200 (the road in a tunnel there), conformed
    /// terrain (just below the road) elsewhere.
    fn hill(x: f64, _z: f64) -> Option<f64> {
        Some(if (800.0..=1200.0).contains(&x) {
            140.0
        } else {
            99.7
        })
    }

    /// The lamps' light fades out at a tunnel's mouths, not where it goes on
    /// in the next edge.
    #[test]
    fn a_tunnels_end_without_a_mouth_goes_on() {
        use ocw_world::tunnels::{AxisSample, SectionKind, mouth::Mouth};
        let samples: Vec<AxisSample> = [0.0, 60.0]
            .map(|s| AxisSample {
                s,
                p: [s, 0.0],
                road_y: 100.0,
                dir: [1.0, 0.0],
                half: 4.0,
                cover: [20.0; 5],
                centre: 25.0,
                side: [25.0; 2],
            })
            .into();
        let mouth = |s: f64, out: f64| Mouth {
            s,
            out,
            kind: SectionKind::Bored,
            beyond: SectionKind::Open,
            road: Vec::new(),
            on_road: 0,
            others: Vec::new(),
        };
        assert_eq!(open_ends(&[], &samples), [false; 2]);
        assert_eq!(open_ends(&[mouth(0.0, -1.0)], &samples), [true, false]);
        // A mouth inside the edge is none of its ends.
        let inside = [mouth(20.0, -1.0), mouth(60.0, 1.0)];
        assert_eq!(open_ends(&inside, &samples), [false, true]);
    }

    #[test]
    fn finds_the_tunnel_with_its_portals() {
        let r = road();
        let s = covered_stretches(&r, &hill, 0.0, 2000.0);
        assert_eq!(s.len(), 1, "{s:?}");
        let (a, b) = s[0];
        assert!((a - (800.0 - PORTAL_M)).abs() <= SCAN_STEP_M, "{a}");
        assert!((b - (1200.0 + PORTAL_M)).abs() <= SCAN_STEP_M, "{b}");
        // No ground, no tunnel; conformed terrain everywhere, no tunnel.
        assert!(covered_stretches(&r, &|_, _| None, 0.0, 2000.0).is_empty());
        assert!(covered_stretches(&r, &|_, _| Some(99.7), 0.0, 2000.0).is_empty());
    }

    #[test]
    fn a_tunnel_cut_by_the_window_is_followed_to_its_ends() {
        let r = road();
        let s = covered_stretches(&r, &hill, 900.0, 1000.0);
        assert_eq!(s.len(), 1, "{s:?}");
        assert!(s[0].0 < 800.0 && s[0].1 > 1200.0, "{s:?}");
        // Scans from other windows (a moving rider) find the same tunnel
        // exactly, so its tube is not rebuilt.
        for from in [0.0, 333.3, 700.7, 1001.1] {
            assert_eq!(covered_stretches(&r, &hill, from, from + 900.0), s);
        }
    }

    #[test]
    fn short_bumps_are_ignored_and_short_gaps_bridged() {
        let r = road();
        // A 4 m bump of terrain over the road: an artefact, not a tunnel.
        let bump = |x: f64, _: f64| {
            Some(if (500.0..504.0).contains(&x) {
                101.0
            } else {
                99.7
            })
        };
        assert!(covered_stretches(&r, &bump, 0.0, 2000.0).is_empty());
        // Two hills with a 10 m dip between them: one tunnel.
        let two = |x: f64, _: f64| {
            Some(
                if (800.0..=900.0).contains(&x) || (910.0..=1000.0).contains(&x) {
                    120.0
                } else {
                    99.7
                },
            )
        };
        assert_eq!(covered_stretches(&r, &two, 0.0, 2000.0).len(), 1);
    }

    #[test]
    fn tunnel_camera_takes_over_before_the_portal_and_hands_back_after() {
        let s = [(796.0, 1204.0)];
        assert!(!tunnel_camera_wanted(&s, 796.0 - ENTER_AHEAD_M - 1.0));
        assert!(tunnel_camera_wanted(&s, 790.0));
        assert!(tunnel_camera_wanted(&s, 1000.0));
        assert!(tunnel_camera_wanted(&s, 1210.0));
        assert!(!tunnel_camera_wanted(&s, 1204.0 + LEAVE_AFTER_M + 1.0));
        // The blend is smooth: half-way after about BLEND_S · ln 2.
        let mut b = 0.0;
        for _ in 0..17 {
            b = smooth_blend(b, true, 1.0 / 60.0);
        }
        assert!((0.4..0.6).contains(&b), "{b}");
        for _ in 0..600 {
            b = smooth_blend(b, true, 1.0 / 60.0);
        }
        assert_eq!(b, 1.0);
    }

    /// No direct sun deep in a tunnel; full sun outside; a short fade
    /// behind each portal.
    #[test]
    fn no_direct_sun_inside_a_tunnel() {
        let r = road();
        let s = covered_stretches(&r, &hill, 0.0, 2000.0);
        assert_eq!(daylight_share(&s, 500.0), 1.0);
        assert_eq!(daylight_share(&s, 1500.0), 1.0);
        assert_eq!(daylight_share(&[], 1000.0), 1.0);
        for d in [850.0, 1000.0, 1150.0] {
            assert_eq!(daylight_share(&s, d), 0.0, "{d}");
        }
        let (a, b) = s[0];
        assert_eq!(daylight_share(&s, a), 1.0);
        assert_eq!(daylight_share(&s, b), 1.0);
        let half = daylight_share(&s, a + PORTAL_M + SUN_REACH_M / 2.0);
        assert!((half - 0.5).abs() < 1e-3, "{half}");
        // Darker the deeper in.
        let mut last = 1.0;
        for i in 0..60 {
            let v = daylight_share(&s, a + f64::from(i));
            assert!(v <= last);
            last = v;
        }
    }

    #[test]
    fn a_blending_eye_in_the_hill_is_pulled_into_the_tube() {
        // The road along x at 100, the portal at x 10: a hill (120) from
        // there on, the tube under it; open ground (99.7) before.
        let ground = |x: f32, _z: f32| Some(if x >= 10.0 { 120.0 } else { 99.7 });
        let rider = Vec3::new(14.0, 101.2, 0.0);
        let tunnel = Vec3::new(9.5, 102.2, 0.0);
        // Behind and over the rider on the open approach, a clear view:
        // as blended.
        let free = Vec3::new(2.0, 104.0, 0.0);
        assert_eq!(envelope_eye(free, tunnel, rider, &ground), free);
        assert_eq!(envelope_eye(free, tunnel, rider, &|_, _| None), free);
        // In the hill over the tube: pulled in, under the crown.
        let inside = Vec3::new(12.0, 112.0, 0.0);
        let e = envelope_eye(inside, tunnel, rider, &ground);
        assert!(
            e.y <= 100.0 + ocw_world::tunnels::CROWN_M as f32 - 1.0 + 1e-4,
            "{e}"
        );
        // Beside the tube in the hill (12 m off the road): pulled in.
        let beside = Vec3::new(12.0, 104.0, 12.0);
        let e = envelope_eye(beside, tunnel, rider, &ground);
        assert!(e.z.abs() < 12.0, "{e}");
        // The tunnel eye itself (under the hill, in the tube) stays.
        assert_eq!(envelope_eye(tunnel, tunnel, rider, &ground), tunnel);
    }

    #[test]
    fn the_tunnel_eye_is_inside_the_tube_behind_the_rider() {
        let r = road();
        let (eye, target) = tunnel_eye(&r, 1000.0, 1.0);
        assert!((eye.x - (1000.0 - TUNNEL_CAM_BEHIND_M as f32)).abs() < 1e-3);
        assert!(eye.y > 100.0 + 1.0 && eye.y < 100.0 + TUBE_WALL_M as f32);
        assert!(eye.z.abs() < r.road_width_m() as f32 / 2.0);
        assert!(target.x > 1000.0 && target.y < 100.0 + TUBE_WALL_M as f32);
    }

    /// At the entry the hillside rises over the road at 30 %: the eye
    /// stays at its place behind the rider inside the tube (where the
    /// terrain is cut away), no jump close to the rider.
    #[test]
    fn at_the_entry_portal_the_eye_stays_behind_the_rider() {
        let r = road();
        for i in 0..40 {
            let d = 800.0 + f64::from(i) * 0.5;
            let (eye, _) = tunnel_eye(&r, d, 0.0);
            assert!((eye.x - (d - TUNNEL_CAM_BEHIND_M) as f32).abs() < 1e-3);
            assert!((eye.y - (100.0 + TUNNEL_CAM_HEIGHT_M)).abs() < 1e-3);
        }
    }

    #[test]
    fn the_tube_encloses_the_road() {
        let r = road();
        let m = tube_meshes(&r, 800.0, 820.0);
        let pos = &m.tube.positions;
        let half = (3.0 + TUBE_SIDE_M) as f32;
        for p in pos {
            assert!((800.0..=820.0).contains(&p[0]), "{p:?}");
            assert!(p[2].abs() <= half + 1e-3, "{p:?}");
            assert!(
                p[1] >= 99.9 && p[1] <= 100.0 + TUBE_CROWN_M as f32 + 0.05,
                "{p:?}"
            );
        }
        // The crown is reached (the arch closes over the road).
        assert!(pos.iter().any(|p| p[1] > 100.0 + TUBE_CROWN_M as f32 - 0.1));
        // Normals point into the tube: at the crown down, on the floor up.
        for (p, n) in pos.iter().zip(&m.tube.normals) {
            if p[1] > 100.0 + TUBE_CROWN_M as f32 - 0.2 {
                assert!(n[1] < 0.0, "{p:?} {n:?}");
            }
            if p[1] < 100.05 && n[1].abs() > 0.5 {
                assert!(n[1] > 0.0, "{p:?} {n:?}");
            }
        }
        // UVs in metres for the texture, lamps and portals.
        assert_eq!(m.tube.uvs.len(), pos.len());
        assert!(!m.glow.indices.is_empty() && !m.lit.indices.is_empty());
    }
}
