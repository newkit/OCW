//! A line belongs to the tile of the midpoint of each span. At a
//! border, part of its surface can belong on a different tile's
//! ground. Draw those cut faces only while both tiles are drawn.
//! The original tile and its trees, ground and roads need no rebuild.
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use ocw_world::package::{TileKey, WorldPackage};

use super::{MeshArrays, RIBBON_LIFT_M, fit_crossings};
use crate::package::{PackageMaterials, PackageWorld};

/// WATR samples are at most five metres apart. The midpoint
/// assigns each span to a tile, so a line end within half a
/// step of the border (rounded out) may be a tile cut.
fn border(p: [f32; 4], key: TileKey, size: f64) -> [i32; 2] {
    let [x, z] = key.origin(size);
    let offset = |d: f64| i32::from(d > size - 3.) - i32::from(d < 3.);
    [offset(f64::from(p[0]) - x), offset(f64::from(p[2]) - z)]
}

pub(super) fn near_border(p: [f32; 4], key: TileKey, size: f32) -> bool {
    border(p, key, f64::from(size)) != [0, 0]
}

#[derive(Default)]
pub(super) struct Ends {
    pub start: Option<HalfSpan>,
    pub end: Option<HalfSpan>,
    pub quiet_start: bool,
    pub last_flow: Option<Vec2>,
}

/// The first sample can be on either side of the border. A span
/// can be repeated from the tile containing that sample. If it is on
/// our side, there is usually just one possible previous tile. At a
/// corner several tiles are possible, so meet on the sample itself.
fn predecessor(p: [f32; 4], owner: TileKey, size: f64) -> Option<TileKey> {
    let point = [f64::from(p[0]), f64::from(p[2])];
    let at = TileKey::containing(point, size);
    if at != owner {
        return Some(at);
    }
    let [dx, dz] = border(p, owner, size);
    ((dx == 0) != (dz == 0)).then_some(TileKey {
        x: owner.x + dx,
        z: owner.z + dz,
    })
}

/// WATR repeats one span at a tile change. Both halves know these
/// two samples, but only one knows each adjoining bend. Meet at the
/// midpoint so both sides can carry the fall and use the same normal,
/// even if the first sample comes just after the tile boundary.
pub(super) fn match_ends(
    points: &[[f32; 4]],
    rows: &mut Vec<[[f32; 3]; 3]>,
    pkg: &WorldPackage,
    key: TileKey,
    replaced: &impl Fn(usize) -> bool,
    first: usize,
) -> Ends {
    let size = f64::from(pkg.tile_size_m);
    let owner = |j: usize| {
        let [a, b] = [points[j], points[j + 1]];
        TileKey::containing([0, 2].map(|i| f64::from(a[i] + b[i]) * 0.5), size)
    };
    let shared = |j: usize, middle: bool| {
        let r = ocw_world::water_lines::ribbon_rows(&points[j..j + 2]);
        if middle {
            [0, 1, 2].map(|i| [0, 1, 2].map(|k| (r[0][i][k] + r[1][i][k]) * 0.5))
        } else {
            r[0]
        }
    };
    let mut ends = Ends::default();
    if owner(0) == key && !replaced(0) {
        if let Some(previous) = predecessor(points[0], key, size) {
            let head = HalfSpan {
                key: previous,
                points: [points[0], points[1]],
                middle: first,
                owner: key,
                outgoing: false,
            };
            rows[0] = shared(0, true);
            ends.start = Some(head);
        } else {
            ends.quiet_start = near_border(points[0], key, pkg.tile_size_m);
        }
    }
    let j = points.len() - 2;
    if owner(j) == key || replaced(j) {
        return ends;
    }
    // A diagonal can pass through a third tile at a corner. Only
    // the predecessor chosen by the receiving tile supplies a half.
    let at_middle = predecessor(points[j], owner(j), size) == Some(key);
    if !at_middle {
        rows.pop();
        if j == 0 || replaced(j - 1) {
            return ends;
        }
    }
    let last = rows.len() - 1;
    rows[last] = shared(j, at_middle);
    // At a midpoint both sides know the fall on the same span.
    // At an original sample only this tile knows the approach. It
    // may rise even when the next leg falls. Ease the current to
    // zero on both sides of that row in either load order.
    ends.last_flow = Some(if at_middle {
        // At a shallow crossing the downstream bank can stay on
        // this tile even beyond the midpoint of the repeated span.
        ends.end = Some(HalfSpan {
            key: owner(j),
            points: [points[j], points[j + 1]],
            middle: first + 3 * last,
            owner: key,
            outgoing: true,
        });
        super::stream_current(&points[j..], 0)
    } else {
        Vec2::ZERO
    });
    ends
}

/// When a tributary ends inside another stream, fade its final
/// span into the through channel. Two terminal spans must never
/// fade into one another and leave a hole.
/// Row offsets refer to the first of the three ribbon vertices.
pub(super) fn blend_mouths(
    streams: &mut MeshArrays,
    through: &[(u32, u32)],
    mouths: &mut [(u32, u32)],
) {
    if mouths.is_empty() || through.is_empty() {
        return;
    }
    let at = |i: u32| Vec3::from(streams.positions[i as usize]);
    let centre = |row: u32| at(row + 1);
    // Compare each span with just the ends in its easting range.
    mouths.sort_unstable_by(|&(_, i), &(_, j)| centre(i).x.total_cmp(&centre(j).x));
    for &(source, row) in through {
        let (a, b) = (centre(row), centre(row + 3));
        let span = b.xz() - a.xz();
        let length2 = span.length_squared();
        if length2 < 0.01 {
            continue;
        }
        let half = |r| (at(r).xz() - at(r + 2).xz()).length() * 0.5;
        let (wa, wb) = (half(row), half(row + 3));
        let margin = wa.max(wb) * 0.5;
        let start = mouths.partition_point(|&(_, i)| centre(i).x < a.x.min(b.x) - margin);
        for &(first, end) in &mouths[start..] {
            let p = centre(end);
            if p.x > a.x.max(b.x) + margin {
                break;
            }
            if source == first {
                continue;
            }
            let t = (p.xz() - a.xz()).dot(span) / length2;
            // Keep two lines that simply meet end to end intact.
            if !(0.0..=1.0).contains(&t) || (row == source && t < 0.05) {
                continue;
            }
            let on = a.lerp(b, t);
            let core = 0.5 * (wa + (wb - wa) * t);
            if (on.y - p.y).abs() <= 0.5 && on.xz().distance_squared(p.xz()) <= core * core {
                for colour in &mut streams.colors[end as usize..end as usize + 3] {
                    colour[3] = 0.;
                }
            }
        }
    }
}

/// The other half of a shared span. Its bank or even the centre
/// can still be on our ground. WATR has no flag for a spring near
/// the border, so the first half may turn out to be ours for good.
pub(super) struct HalfSpan {
    /// The tile which would normally supply this half.
    pub(super) key: TileKey,
    points: [[f32; 4]; 2],
    middle: usize,
    owner: TileKey,
    outgoing: bool,
}

impl HalfSpan {
    pub(super) fn repeated(&self, pkg: &WorldPackage) -> bool {
        pkg.look
            .water_lines
            .as_ref()
            .and_then(|w| w.tiles.get(&self.key))
            .is_some_and(|lines| {
                lines.iter().any(|line| {
                    if self.outgoing {
                        line.points.starts_with(&self.points)
                    } else {
                        line.points.ends_with(&self.points)
                    }
                })
            })
    }

    /// Drape cuts at the terrain grid, so no triangle straddles
    /// the border. Draw only the part for which we have ground.
    pub(super) fn keep_own_ground(&self, m: &mut MeshArrays, pkg: &WorldPackage) {
        let size = f64::from(pkg.tile_size_m);
        let mut dst = 0;
        for start in (0..m.indices.len()).step_by(3) {
            let t = [0, 1, 2].map(|i| m.indices[start + i]);
            if ground_tile(m, t, size) == self.owner {
                m.indices[dst..dst + 3].copy_from_slice(&t);
                dst += 3;
            }
        }
        m.indices.truncate(dst);

        // At Malbun the first known sample lies 2.4 m inside the
        // visible meadow. Soften the exposed end until the preceding
        // tile supplies the course. Never guess a route to the border.
        let [a, b] = self.points.map(|[x, _, z, _]| Vec2::new(x, z));
        if !self.outgoing
            && TileKey::containing([f64::from(a.x), f64::from(a.y)], size) == self.owner
            && m.uvs.first().is_some_and(|uv| uv[1] == super::KIND_DRAPED)
        {
            // The midpoint stays opaque, even on a short last span.
            let half = (b - a) * 0.5;
            let length2 = half.length_squared();
            if length2 > 0. {
                for (&p, c) in m.positions.iter().zip(&mut m.colors) {
                    c[3] = ((Vec3::from(p).xz() - a).dot(half) / length2).clamp(0., 1.);
                }
            }
        }
    }

    pub(super) fn drape(
        &self,
        streams: &MeshArrays,
        grid: super::drape::Grid,
        ground: &dyn Fn(f64, f64) -> Option<f64>,
    ) -> MeshArrays {
        let row = self.middle..self.middle + 3;
        let mid = &streams.positions[row.clone()];
        let outer = ocw_world::water_lines::ribbon_rows(&self.points);
        let mut half = MeshArrays::default();
        if self.outgoing {
            half.positions.extend_from_slice(mid);
            half.positions.extend(outer[1]);
        } else {
            half.positions.extend(outer[0]);
            half.positions.extend_from_slice(mid);
        }
        half.uvs.extend_from_slice(&streams.uvs[row.clone()]);
        half.uvs.extend_from_within(..);
        if let Some(flow) = streams.uvs_b.get(row) {
            if self.outgoing {
                half.uvs_b.extend_from_slice(flow);
            } else {
                // A possible spring has no known incoming current.
                half.uvs_b.resize(3, [0.; 2]);
            }
            half.uvs_b.extend_from_slice(flow);
        }
        super::ribbon_quad(&mut half, [0, 1, 4, 3]);
        super::ribbon_quad(&mut half, [1, 2, 5, 4]);
        super::drape::drape(&half, grid, ground, &[], &[0])
    }

    pub(super) fn wait(
        self,
        streams: &MeshArrays,
        grid: super::drape::Grid,
        ground: &dyn Fn(f64, f64) -> Option<f64>,
    ) -> Option<Edge> {
        let water = self.drape(streams, grid, ground);
        // Usually the entire downstream half lies on the other tile.
        if self.outgoing
            && !water
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .any(|&t| ground_tile(&water, t, grid.spacing * grid.cells) == self.owner)
        {
            return None;
        }
        Some(Edge {
            key: self.key,
            water,
            roads: default(),
            source: Some(self),
            ready: false,
        })
    }
}

pub(crate) struct Edge {
    key: TileKey,
    source: Option<HalfSpan>,
    water: MeshArrays,
    roads: MeshArrays,
    /// A piece over known ground leaves the worker already fitted.
    ready: bool,
}

impl Edge {
    pub fn bytes(&self) -> u64 {
        (self.water.bytes() + self.roads.bytes()) as u64
    }

    /// If this worker already has the ground below the face, finish
    /// the height and road clearance here and keep no road copy.
    pub(super) fn prepare(&mut self, pkg: &WorldPackage, roads: &MeshArrays) {
        let near = if roads.indices.is_empty() {
            default()
        } else {
            super::crossings::near(&self.water, roads)
        };
        self.ready = self.source.is_none() && pkg.tiles.contains_key(&self.key);
        if self.ready {
            self.lift(pkg);
            fit_crossings(&mut self.water, &near, Some(pkg));
        } else {
            self.roads = near;
        }
    }

    /// The other tile might return, so keep the uncut piece.
    pub(super) fn on_own_ground(&self, pkg: &WorldPackage) -> MeshArrays {
        let Some(span) = &self.source else {
            return default();
        };
        let mut m = self.water.clone();
        span.keep_own_ground(&mut m, pkg);
        fit_crossings(&mut m, &self.roads, Some(pkg));
        m
    }

    pub(super) fn finish(&mut self, pkg: &WorldPackage) -> MeshArrays {
        if self.ready {
            return std::mem::take(&mut self.water);
        }
        if self.source.as_ref().is_some_and(|span| span.repeated(pkg)) {
            return default();
        }
        self.lift(pkg);
        fit_crossings(&mut self.water, &self.roads, Some(pkg));
        std::mem::take(&mut self.water)
    }

    /// A vertex on the far edge can belong to a third, still missing
    /// tile, even on a warm load. The tile below the face has that
    /// very same sample. Never extrapolate across a missing tile.
    fn lift(&mut self, pkg: &WorldPackage) {
        let size = f64::from(pkg.tile_size_m);
        let key = self.source.as_ref().map_or(self.key, |span| span.owner);
        let [ox, oz] = key.origin(size);
        let end = size - 1e-4;
        for [x, y, z] in &mut self.water.positions {
            let (x, z) = (f64::from(*x), f64::from(*z));
            if let Some(h) = pkg
                .surface_height(x, z)
                .or_else(|| pkg.surface_height(x.clamp(ox, ox + end), z.clamp(oz, oz + end)))
            {
                *y = y.max(h as f32 + RIBBON_LIFT_M);
            }
        }
    }
}

fn ground_tile(m: &MeshArrays, t: [u32; 3], size: f64) -> TileKey {
    let at = [0, 2].map(|c| {
        t.iter()
            .map(|&i| f64::from(m.positions[i as usize][c]))
            .sum::<f64>()
            / 3.
    });
    TileKey::containing(at, size)
}

/// The grid cuts in drape have already put each triangle on one
/// side of the border. A cut vertex can occur in several of them.
pub(super) fn separate(
    pkg: &WorldPackage,
    key: TileKey,
    m: &mut MeshArrays,
    edges: &mut Vec<Edge>,
) {
    let size = f64::from(pkg.tile_size_m);
    let [ox, oz] = key.origin(size);
    if !m.positions.iter().any(|&[x, _, z]| {
        !(ox..=ox + size).contains(&f64::from(x)) || !(oz..=oz + size).contains(&f64::from(z))
    }) {
        return;
    }
    let mut ids = std::collections::HashMap::new();
    let mut dst = 0;
    for start in (0..m.indices.len()).step_by(3) {
        let t = [0, 1, 2].map(|i| m.indices[start + i]);
        let other = ground_tile(m, t, size);
        if other != key {
            let index = edges
                .iter()
                .position(|e| e.key == other)
                .unwrap_or_else(|| {
                    edges.push(Edge {
                        key: other,
                        source: None,
                        ready: false,
                        water: default(),
                        roads: default(),
                    });
                    edges.len() - 1
                });
            let w = &mut edges[index].water;
            for i in t {
                let j = *ids.entry((index, i)).or_insert_with(|| {
                    let k = i as usize;
                    w.positions.push(m.positions[k]);
                    w.normals.push(m.normals[k]);
                    w.colors.push(m.colors[k]);
                    w.uvs.push(m.uvs[k]);
                    if !m.uvs_b.is_empty() {
                        w.uvs_b.push(m.uvs_b[k]);
                    }
                    w.positions.len() as u32 - 1
                });
                w.indices.push(j);
            }
            continue;
        }
        m.indices[dst..dst + 3].copy_from_slice(&t);
        dst += 3;
    }
    m.indices.truncate(dst);
}

#[derive(Component)]
pub(crate) struct Waiting(usize, Edge);

/// A tile's samples can arrive before its ground is drawn, and remain
/// in memory when the ground goes out of range. Keep the small piece
/// over that tile with its source but show it with the ground below.
#[derive(Component)]
pub(crate) struct OverGround(crate::package::TileId);

impl OverGround {
    fn visibility(&self, tiles: &crate::package::TileStreamer) -> Visibility {
        if tiles.loaded.contains_key(&self.0) {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        }
    }
}

pub(crate) fn attach(commands: &mut Commands, parent: Entity, member: usize, edges: Vec<Edge>) {
    for edge in edges {
        commands.spawn((ChildOf(parent), Waiting(member, edge)));
    }
}

/// A child goes with its tile if the rider leaves before the ground
/// arrives. Once fitted, ordinary pieces only need visibility
/// changes. Keep the spare half of a repeated span for when
/// the adjoining tile goes out of range again.
pub(crate) fn finish(
    mut commands: Commands,
    world: Res<PackageWorld>,
    tiles: Res<crate::package::TileStreamer>,
    materials: Res<PackageMaterials>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut waiting: Query<(Entity, &ChildOf, &mut Waiting, Has<Mesh3d>)>,
    mut pieces: Query<(&OverGround, &mut Visibility)>,
) {
    if tiles.ground_changed {
        for (ground, mut visibility) in &mut pieces {
            visibility.set_if_neq(ground.visibility(&tiles));
        }
    }
    let mut surface = |m: MeshArrays| {
        (
            Mesh3d(crate::mesh_kind::add(&mut meshes, m.mesh(), "water")),
            MeshMaterial3d(materials.water.clone()),
            NotShadowCaster,
        )
    };
    let on_ground = |id| {
        let ground = OverGround(id);
        let visibility = ground.visibility(&tiles);
        (ground, visibility)
    };
    for (entity, parent, mut wait, drawn) in &mut waiting {
        let id = (wait.0, wait.1.key);
        let substitute = wait.1.source.is_some();
        let changed = wait.is_added() || world.is_changed();
        if !changed && (!substitute || !tiles.ground_changed) {
            continue;
        }
        let other_drawn = substitute && tiles.loaded.contains_key(&id);
        // When the two tiles take turns, exactly one draws this piece.
        if !changed && other_drawn != drawn {
            continue;
        }
        let Some(pkg) = world.set.members().get(id.0).and_then(|m| m.package()) else {
            continue;
        };
        let known = wait.1.ready || pkg.tiles.contains_key(&id.1);
        let m = if let Some(span) = &wait.1.source
            && (!known || span.repeated(pkg))
        {
            if other_drawn {
                if drawn {
                    commands
                        .entity(entity)
                        .try_remove::<(Mesh3d, MeshMaterial3d<super::WaterMaterial>)>();
                }
                continue;
            }
            if drawn {
                continue;
            }
            let m = wait.1.on_own_ground(pkg);
            if m.indices.is_empty() {
                continue;
            }
            m
        } else if known {
            commands.entity(entity).try_remove::<Waiting>();
            if let Some(owner) = wait.1.source.as_ref().map(|s| s.owner) {
                // A true spring can start just across a corner. Fit
                // each piece to its own tile, which can arrive later
                // than the one that told us this was a spring.
                let mut outside = Vec::new();
                separate(pkg, owner, &mut wait.1.water, &mut outside);
                for mut e in outside {
                    e.prepare(pkg, &wait.1.roads);
                    let mut child = commands.spawn(ChildOf(parent.parent()));
                    if e.ready {
                        child.insert((surface(e.water), on_ground((id.0, e.key))));
                    } else {
                        child.insert(Waiting(id.0, e));
                    }
                }
            } else {
                commands.entity(entity).try_insert(on_ground(id));
            }
            wait.1.finish(pkg)
        } else {
            continue;
        };
        if m.indices.is_empty() {
            commands.entity(entity).try_despawn();
            continue;
        }
        commands.entity(entity).try_insert(surface(m));
    }
}
