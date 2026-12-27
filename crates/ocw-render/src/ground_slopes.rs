//! The slope of the ground at every pixel (spec 4.5 *The light on steep
//! edges*).
//!
//! The terrain's mesh is a 5 m grid whose cells are all split along the
//! same diagonal. Until v-next its light came from one normal per vertex,
//! blended over each triangle. On a terrace wall or a bank – one cell
//! wide, running obliquely over the grid – the vertices at the wall's
//! crest and foot are alternately steep and nearly flat, and the blend
//! over triangles turned that into a row of dark triangles: the teeth of
//! a saw, one per cell. Neither the sun's shadow (the terrain does not
//! cast into the shadow maps) nor the ambient occlusion nor the heights'
//! precision had a part in it.
//!
//! The mesh stays as it is. The light takes its slope from the cubic
//! B-spline surface through the same heights, which knows no triangles;
//! on steep ground they are evened along the contour first (`evened`),
//! else the steps of an oblique wall on the grid show as stripes. The
//! surface's two derivatives, each on the grid of its own midpoints, are in one
//! small texture per tile ([`TileSlopes`], RG16F, one texel per sample
//! and one more per side), and `ground.wesl` (`ground_normal`) reads each
//! with one bilinear sample. [`TileSlopes::normal`] is its CPU twin.

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::{AsyncComputeTaskPool, Task, futures::check_ready};
use ocw_world::package::TileKey;
use ocw_world::{Tile, WorldPackage};

use crate::ground::TerrainMaterial;
use crate::package::{PackageWorld, TileBuildPace, TileId, TileStreamer};
use crate::turns::Turn;

/// How many samples outside its grid a tile's slopes depend on.
pub const RING: usize = 4;

/// Steepness (rise per metre) from which the heights are evened along the
/// contour, and from which wholly.
const STEEP: (f32, f32) = (0.25, 0.6);

/// The heights (`m × m`) for the light: on steep ground each one averaged
/// along the contour line over two cells to both sides (weights 1 2 3 2 1).
///
/// A wall that runs obliquely over the grid is a staircase in the samples,
/// up and down once per row it crosses. Lit as they are, those steps are
/// stripes down the wall. Along the contour the true ground hardly
/// changes, so nothing else is lost; across it nothing is averaged, crest
/// and foot stay as sharp as they were. The outer three rows and columns
/// stay as they are.
fn evened(h: &[f32], m: usize, spacing: f32) -> Vec<f32> {
    // The wall's direction: the slopes over five samples each way, wide
    // enough not to follow the steps themselves.
    let mut slope = vec![[0.0f32; 2]; m * m];
    for k in 1..m - 1 {
        for i in 1..m - 1 {
            let j = k * m + i;
            slope[j] = [
                (h[j + 1] - h[j - 1]) / (2.0 * spacing),
                (h[j + m] - h[j - m]) / (2.0 * spacing),
            ];
        }
    }
    let blur = |from: &[[f32; 2]], step: usize, j: usize| {
        let mut sum = [0.0f32; 2];
        for (q, w) in [1.0, 4.0, 6.0, 4.0, 1.0].into_iter().enumerate() {
            let v = from[j + q * step - 2 * step];
            sum[0] += v[0] * w / 16.0;
            sum[1] += v[1] * w / 16.0;
        }
        sum
    };
    let mut rows = slope.clone();
    for k in 1..m - 1 {
        for i in 3..m - 3 {
            rows[k * m + i] = blur(&slope, 1, k * m + i);
        }
    }
    let mut out = h.to_vec();
    for k in 3..m - 3 {
        for i in 3..m - 3 {
            let j = k * m + i;
            let g = blur(&rows, m, j);
            let steep = g[0].hypot(g[1]);
            let t = ((steep - STEEP.0) / (STEEP.1 - STEEP.0)).clamp(0.0, 1.0);
            if t <= 0.0 {
                continue;
            }
            let along = [-g[1] / steep, g[0] / steep];
            let height = |q: f32| {
                let (x, z) = (i as f32 + along[0] * q, k as f32 + along[1] * q);
                let (a, b) = ((x as usize).min(m - 2), (z as usize).min(m - 2));
                let (s, t) = (x - a as f32, z - b as f32);
                let j = b * m + a;
                (h[j] * (1.0 - s) + h[j + 1] * s) * (1.0 - t)
                    + (h[j + m] * (1.0 - s) + h[j + m + 1] * s) * t
            };
            let mean = (height(-2.0) + height(2.0)) / 9.0
                + (height(-1.0) + height(1.0)) * 2.0 / 9.0
                + h[j] * 3.0 / 9.0;
            out[j] += t * (mean - h[j]);
        }
    }
    out
}

/// The slopes of one tile's ground: `size × size` texels, `size` = the
/// grid's samples per side + 1.
///
/// Texel (a, b) holds the rise per metre to the east at grid point
/// (a − ½, b) and the rise per metre to the south at (a, b − ½).
#[derive(Clone, Debug, PartialEq)]
pub struct TileSlopes {
    pub size: usize,
    pub data: Vec<[f32; 2]>,
    /// Neighbour tiles were not there ([`Self::of_tile`]).
    pub open: Option<Box<OpenBorder>>,
}

/// What a tile lit without some of its neighbours keeps, to be lit again
/// when they come ([`mend_slopes`]).
#[derive(Clone, Debug, PartialEq)]
pub struct OpenBorder {
    /// The tile's heights as drawn.
    heights: Vec<f32>,
    /// The neighbours that were not there.
    missing: Vec<TileKey>,
}

/// The tiles in the world whose slopes wait for a neighbour, and the one
/// being calculated again.
#[derive(Default)]
pub(crate) struct OpenBorders {
    waiting: HashMap<TileId, OpenBorder>,
    mending: Option<(TileId, Task<Option<TileSlopes>>)>,
}

impl OpenBorders {
    /// Tile `id` was drawn with slopes that lack `open`; `comes` says
    /// whether the world has a tile at all (at the world's edge there is
    /// nothing to wait for).
    pub(crate) fn drawn(
        &mut self,
        id: TileId,
        open: Option<Box<OpenBorder>>,
        comes: impl Fn(&TileKey) -> bool,
    ) {
        self.gone(id);
        if let Some(mut open) = open {
            open.missing.retain(comes);
            if !open.missing.is_empty() {
                self.waiting.insert(id, *open);
            }
        }
    }

    /// Tile `id` was dropped.
    pub(crate) fn gone(&mut self, id: TileId) {
        self.waiting.remove(&id);
        if self.mending.as_ref().is_some_and(|(m, _)| *m == id) {
            self.mending = None;
        }
    }
}

/// Lights a tile again whose neighbour came after it was built (after a
/// jump, on a fast flight), so the light has no line along their border.
/// Only its slope texture is made anew, one tile at a time in the
/// background, and after the tiles still to be built.
pub(crate) fn mend_slopes(
    world: Option<Res<PackageWorld>>,
    mut streamer: ResMut<TileStreamer>,
    mut images: ResMut<Assets<Image>>,
    mut terrain: ResMut<Assets<TerrainMaterial>>,
    pace: Option<Res<TileBuildPace>>,
) {
    let Some(world) = world else {
        return;
    };
    let member = |id: TileId| world.set.members().get(id.0);
    if let Some((id, task)) = &mut streamer.open_borders.mending {
        let id = *id;
        let Some(slopes) = check_ready(task) else {
            return;
        };
        streamer.open_borders.mending = None;
        if let Some(mut slopes) = slopes
            && let Some(mut m) = streamer.terrain.get(&id).and_then(|h| terrain.get_mut(h))
        {
            m.extension.slopes = Some(images.add(slopes.image()));
            let open = slopes.open.take();
            let comes = |k: &TileKey| member(id).is_some_and(|m| m.has_tile(k));
            streamer.open_borders.drawn(id, open, comes);
        }
    }
    if streamer.open_borders.waiting.is_empty() || streamer.builds() {
        return;
    }
    let came = |(id, open): (&TileId, &OpenBorder)| {
        let pkg = member(*id)?.package()?;
        let any = open.missing.iter().any(|k| pkg.tiles.contains_key(k));
        any.then(|| (*id, pkg.clone()))
    };
    let Some((id, pkg)) = streamer.open_borders.waiting.iter().find_map(came) else {
        return;
    };
    let Some(open) = streamer.open_borders.waiting.remove(&id) else {
        return;
    };
    let turn = if pace.is_some_and(|p| p.between_frames) {
        streamer.turns.work()
    } else {
        Turn::none()
    };
    let task = AsyncComputeTaskPool::get().spawn(async move {
        turn.pause().await;
        TileSlopes::of_heights(&pkg, id.1, open.heights)
    });
    streamer.open_borders.mending = Some((id, task));
}

impl TileSlopes {
    /// The slopes of a grid of `n × n` heights `spacing` metres apart.
    /// `height(i, k)` also answers [`RING`] samples outside the grid: the
    /// neighbour tile's, so two tiles agree along their border, or `None`
    /// where there is none (the ground goes on as it comes).
    pub fn new(n: usize, spacing: f32, height: &dyn Fn(i64, i64) -> Option<f32>) -> Self {
        assert!(n > RING, "a grid has more samples than the ring");
        let ring = RING as i64;
        // The heights with the ring all round.
        let m = n + 2 * RING;
        let last = n as i64 - 1;
        let inside = |i: i64, k: i64| height(i, k).unwrap_or(0.0);
        let mut h = Vec::with_capacity(m * m);
        for k in -ring..=last + ring {
            for i in -ring..=last + ring {
                h.push(height(i, k).unwrap_or_else(|| {
                    // Mirrored through the border: the slope goes on.
                    let (ci, ck) = (i.clamp(0, last), k.clamp(0, last));
                    2.0 * inside(ci, ck) - inside(2 * ci - i, 2 * ck - k)
                }));
            }
        }
        let h = evened(&h, m, spacing);
        // Column (row) i of the grid, −1 and n too.
        let at = |i: usize, k: usize| h[(k + RING - 1) * m + i + RING - 1];
        // The cubic B-spline's weights (1, 4, 1) / 6 across each difference.
        let size = n + 1;
        let across = |a: f32, b: f32, c: f32| (a + 4.0 * b + c) / (6.0 * spacing);
        let mut data = Vec::with_capacity(size * size);
        for b in 0..size {
            for a in 0..size {
                // `at` counts from the grid's −1. The last row (column) of
                // a texture one larger than the grid is read by nobody.
                let (k, i) = (b + 1, a + 1);
                let east = |k: usize| at(a + 1, k) - at(a, k);
                let south = |i: usize| at(i, b + 1) - at(i, b);
                data.push([
                    across(east(k - 1), east(k), east(k + 1)),
                    across(south(i - 1), south(i), south(i + 1)),
                ]);
            }
        }
        Self {
            size,
            data,
            open: None,
        }
    }

    /// The slopes of a tile as drawn (`positions`: its terrain mesh's
    /// vertices, [`crate::package::drawn_terrain`]), the neighbour tiles'
    /// heights from the package.
    pub fn of_tile(
        pkg: &WorldPackage,
        key: TileKey,
        tile: &Tile,
        positions: &[[f32; 3]],
    ) -> Option<Self> {
        let n = pkg.samples as usize;
        if tile.heights.len() != n * n {
            return None;
        }
        Self::of_heights(pkg, key, positions.iter().map(|p| p[1]).collect())
    }

    /// [`Self::of_tile`] for the tile's drawn heights.
    fn of_heights(pkg: &WorldPackage, key: TileKey, heights: Vec<f32>) -> Option<Self> {
        let n = pkg.samples as usize;
        if n <= RING || heights.len() != n * n {
            return None;
        }
        let last = n as i64 - 1;
        let mut slopes = Self::new(n, pkg.spacing_m() as f32, &|i, k| {
            let side = |v: i64| i32::from(v > last) - i32::from(v < 0);
            let (dx, dz) = (side(i), side(k));
            if (dx, dz) == (0, 0) {
                return Some(heights[k as usize * n + i as usize]);
            }
            // Neighbours share the samples on their border.
            let (i, k) = (i - i64::from(dx) * last, k - i64::from(dz) * last);
            let other = pkg.tiles.get(&TileKey {
                x: key.x + dx,
                z: key.z + dz,
            })?;
            other.heights.get(k as usize * n + i as usize).copied()
        });
        let missing: Vec<TileKey> = (-1..=1)
            .flat_map(|dz| (-1..=1).map(move |dx| (dx, dz)))
            .map(|(dx, dz)| TileKey {
                x: key.x + dx,
                z: key.z + dz,
            })
            .filter(|k| *k != key && !pkg.tiles.contains_key(k))
            .collect();
        if !missing.is_empty() {
            slopes.open = Some(Box::new(OpenBorder { heights, missing }));
        }
        Some(slopes)
    }

    /// One component between the texels, as the GPU samples it.
    fn sample(&self, c: usize, u: f32, v: f32) -> f32 {
        let last = (self.size - 1) as f32;
        let (u, v) = (u.clamp(0.0, last), v.clamp(0.0, last));
        let (a, b) = (
            (u as usize).min(self.size - 2),
            (v as usize).min(self.size - 2),
        );
        let (s, t) = (u - a as f32, v - b as f32);
        let at = |a: usize, b: usize| self.data[b * self.size + a][c];
        (at(a, b) * (1.0 - s) + at(a + 1, b) * s) * (1.0 - t)
            + (at(a, b + 1) * (1.0 - s) + at(a + 1, b + 1) * s) * t
    }

    /// The ground's normal at grid point (x, z) (0 … samples − 1, between
    /// the samples too): the CPU twin of `ground_normal` in `ground.wesl`.
    pub fn normal(&self, x: f32, z: f32) -> Vec3 {
        let east = self.sample(0, x + 0.5, z);
        let south = self.sample(1, x, z + 0.5);
        Vec3::new(-east, 1.0, -south).normalize()
    }

    /// Bytes of the texture.
    pub fn bytes(&self) -> usize {
        self.data.len() * 4
    }

    /// Bytes kept until the missing neighbours come.
    pub fn open_bytes(&self) -> usize {
        self.open.as_ref().map_or(0, |o| o.heights.len() * 4)
    }

    /// The texture (RG16F, sampled bilinearly on every device).
    pub fn image(&self) -> Image {
        let half = crate::terrain_shadow::f16_bits;
        let mut bytes = Vec::with_capacity(self.bytes());
        for t in &self.data {
            bytes.extend(half(t[0]).to_le_bytes());
            bytes.extend(half(t[1]).to_le_bytes());
        }
        let mut image = Image::new(
            Extent3d {
                width: self.size as u32,
                height: self.size as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            bytes,
            TextureFormat::Rg16Float,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor::linear());
        image
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 41;
    const SPACING: f32 = 5.0;

    /// A terrace whose wall runs at `angle` over the grid, narrower than a
    /// cell or not.
    #[derive(Clone, Copy)]
    struct Terrace {
        /// The wall's direction (east, south).
        along: [f32; 2],
        height_m: f32,
        width_m: f32,
    }

    impl Terrace {
        fn new(angle_deg: f32, height_m: f32, width_m: f32) -> Self {
            let (south, east) = angle_deg.to_radians().sin_cos();
            Self {
                along: [east, south],
                height_m,
                width_m,
            }
        }

        fn height(&self, i: i64, k: i64) -> f32 {
            let (x, z) = (i as f32 * SPACING - 100.0, k as f32 * SPACING - 100.0);
            let across = z * self.along[0] - x * self.along[1];
            self.height_m * (0.5 - across / self.width_m).clamp(0.0, 1.0)
        }

        /// How unevenly the wall is lit for the ground's `normal` at a
        /// grid point: a sun 31° high opposite it, the direct light (N · L)
        /// along its middle, the mean change from one quarter metre to
        /// the next.
        fn teeth(&self, sun: Vec3, normal: &dyn Fn(f32, f32) -> Vec3) -> f32 {
            let sun = sun.normalize();
            let light = |q: i32| {
                let q = q as f32 * 0.25;
                let at = |v: f32| (q * v + 100.0) / SPACING;
                let n = normal(at(self.along[0]), at(self.along[1]));
                n.dot(sun).max(0.0)
            };
            (-240..240)
                .map(|q| (light(q + 1) - light(q)).abs())
                .sum::<f32>()
                / 480.0
        }

        /// As the terrain was lit before: the vertices' normals (central
        /// differences) blended over the cell's triangle.
        fn blended(&self, x: f32, z: f32) -> Vec3 {
            let vertex = |i: i64, k: i64| {
                Vec3::new(
                    self.height(i - 1, k) - self.height(i + 1, k),
                    2.0 * SPACING,
                    self.height(i, k - 1) - self.height(i, k + 1),
                )
                .normalize()
            };
            let (i, k) = (x.floor() as i64, z.floor() as i64);
            let (a, b) = (x - i as f32, z - k as f32);
            let (n10, n01) = (vertex(i + 1, k), vertex(i, k + 1));
            if a + b <= 1.0 {
                vertex(i, k) * (1.0 - a - b) + n10 * a + n01 * b
            } else {
                vertex(i + 1, k + 1) * (a + b - 1.0) + n01 * (1.0 - a) + n10 * (1.0 - b)
            }
            .normalize()
        }
    }

    /// The worst wall's and the mean unevenness over 36 directions, lit
    /// as before and now; the sun `across` the wall (1 behind it, −1 in
    /// front) and `along` it.
    fn walls(size: (f32, f32), up: f32, across: f32, along: f32) -> [[f32; 2]; 2] {
        let mut out = [[0.0f32; 2]; 2];
        for angle in (0..180).step_by(5) {
            let t = Terrace::new(angle as f32, size.0, size.1);
            let [e, s] = t.along;
            let sun = Vec3::new(s * across + e * along, up, s * along - e * across);
            let slopes = TileSlopes::new(N, SPACING, &|i, k| Some(t.height(i, k)));
            let old = t.teeth(sun, &|x, z| t.blended(x, z));
            let new = t.teeth(sun, &|x, z| slopes.normal(x, z));
            for (o, v) in out.iter_mut().zip([old, new]) {
                *o = [o[0].max(v), o[1] + v / 36.0];
            }
        }
        out
    }

    /// The bug (2026-12-27, Tenerife): a row of dark teeth along the
    /// terrace edges, from the vertex normals blended over the triangles.
    #[test]
    fn a_terrace_wall_is_lit_without_teeth() {
        for size in [(5.0, 3.0), (5.0, 8.0), (3.0, 1.0)] {
            for across in [1.0, -1.0] {
                let [old, new] = walls(size, 0.6, across, 0.0);
                assert!(old[0] > 0.008, "{size:?} shows the teeth: {old:?}");
                assert!(new[0] < 0.4 * old[0], "{size:?}: {new:?} ({old:?})");
            }
        }
    }

    /// With the sun along a wall the steps of its samples would show as
    /// stripes, worse than the teeth (0.0044 to 0.0035 without the evening
    /// along the contour).
    #[test]
    fn a_wall_lit_along_its_face_has_no_new_stripes() {
        let [old, new] = walls((8.0, 5.0), 0.5, -0.3, 1.0);
        assert!(new[1] < old[1], "{new:?} ({old:?})");
    }

    /// Even ground keeps its light: on a plane the slope is exact
    /// everywhere, up to and along the tile's border, with and without
    /// neighbours.
    #[test]
    fn a_plane_keeps_its_slope_to_the_border() {
        let plane = |i: i64, k: i64| 100.0 + i as f32 * 0.5 - k as f32 * 1.25;
        let want = Vec3::new(-0.1, 1.0, 0.25).normalize();
        let last = N as i64 - 1;
        let alone = |i: i64, k: i64| {
            ((0..=last).contains(&i) && (0..=last).contains(&k)).then(|| plane(i, k))
        };
        for slopes in [
            TileSlopes::new(N, SPACING, &|i, k| Some(plane(i, k))),
            TileSlopes::new(N, SPACING, &alone),
        ] {
            for q in 0..=80 {
                let v = q as f32 * 0.5;
                for p in [[v, 0.0], [v, 40.0], [0.0, v], [40.0, v], [v, 17.3]] {
                    let n = slopes.normal(p[0], p[1]);
                    assert!((n - want).length() < 1e-4, "{p:?}: {n}");
                }
            }
        }
    }

    /// Two tiles light their common border alike: no line where they meet.
    #[test]
    fn neighbour_tiles_agree_along_their_border() {
        let h = |i: i64, k: i64| ((i * 7 + k * 13) % 11) as f32 + (i * k) as f32 * 0.02;
        let last = N as i64 - 1;
        let west = TileSlopes::new(N, SPACING, &|i, k| Some(h(i, k)));
        let east = TileSlopes::new(N, SPACING, &|i, k| Some(h(i + last, k)));
        for q in 0..=160 {
            let z = q as f32 * 0.25;
            let (a, b) = (west.normal(last as f32, z), east.normal(0.0, z));
            assert!((a - b).length() < 1e-5, "z {z}: {a} {b}");
        }
    }

    /// The texture holds the slopes as halves, one texel more per side
    /// than the grid has samples.
    #[test]
    fn the_texture_has_the_slopes() {
        let slopes = TileSlopes::new(N, SPACING, &|i, _| Some(i as f32 * 2.5));
        let image = slopes.image();
        assert_eq!(image.width(), N as u32 + 1);
        let data = image.data.as_ref().expect("data");
        assert_eq!(data.len(), slopes.bytes());
        assert_eq!(data[..4], [0x00, 0x38, 0x00, 0x00], "0.5 east, 0 south");
    }

    /// The shader lights the ground with the slope texture, not with the
    /// blended vertex normals, and reads it as [`TileSlopes::normal`] does.
    #[test]
    fn the_shader_takes_the_slopes() {
        let wesl = include_str!("ground.wesl");
        let (_, fragment) = wesl.split_once("fn fragment(").expect("fragment");
        let (_, body) = fragment.split_once(") -> FragmentOutput {").expect("body");
        let body: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
        // The first thing it does, for every tile with a slope texture
        // (`tile.z`, its samples per side).
        assert!(
            body.starts_with(
                "var in = vertex_out; if look.tile.z > 1.5 { \
                 in.world_normal = ground_normal("
            ),
            "{}",
            &body[..200]
        );
        assert!(wesl.contains("(p + vec2<f32>(1.0, 0.5)) / size, 0.0).x"));
        assert!(wesl.contains("(p + vec2<f32>(0.5, 1.0)) / size, 0.0).y"));
    }
}
