//! The hemisphere sky light (spec 4.6.7, realism plan stage L2): the
//! ambient light on the world comes from above in the sky's colour and from
//! below in the colour and brightness of the ground around the rider,
//! instead of the same white from everywhere.
//!
//! Bevy has one ambient colour for the whole scene (`GlobalAmbientLight`,
//! [`crate::sky`]); it stays as it is. [`Hemisphere`] says how much of it a
//! surface facing up and one facing down get, by colour, and
//! `terrain_shadow.wesl`'s `lit` multiplies that into the ambient light of
//! everything it lights (ground, roads, houses, plants, far terrain,
//! water). [`Hemisphere::factor`] is its CPU twin. The three values travel
//! in the world globals ([`crate::world_globals`]): no texture, the same on
//! every platform.
//!
//! - **From above:** the light model's skylight, blue under a clear sky,
//!   grey under clouds, as bright as the flat ambient light was: level
//!   ground keeps its brightness. At night in a town it has a share of the
//!   lamps' warm glow in the sky ([`town_tint`]), as in the light grid.
//! - **From below:** what the ground sends back of the sky and of the sun
//!   (or the moon). Its colour is the drawn ground's around the rider
//!   (land use and satellite map: [`GroundColours`]; the orthophoto near the
//!   roads: [`PhotoColours`]), with the rain's and the snow's change on it ([`SurfaceWeather`]); it follows the rider in
//!   [`EASE_S`], so it never jumps. The sun's part ends in the mountains'
//!   shadow, at each surface by itself.
//! - **The night brightness** (`display.night_brightness`) stays the least
//!   light from below as from above.
//!
//! **Riders, bikes, vehicles, animals, aircraft** and whatever else has
//! Bevy's own material or a shader built on it do not go through `lit`. For
//! them Bevy's one ambient function (`pbr_ambient.wesl`, our version of it)
//! does the same ([`Hemisphere::factor_free`]), with the same values in the
//! globals every view binds ([`scene_globals`]): no material, binding,
//! pipeline or draw call more, and a rider in the workshop, whose camera has
//! an ambient light of its own, keeps the workshop's light. What is on the
//! road under them is the road, not the land's mean ([`road`]).
//!
//! [`Sources`] is the one place the sky's and the ground's light come in.
//! Near the rider the light grid ([`crate::light_grid`]) takes its place,
//! where it is on, for the world and for the free things alike.
//!
//! `light.hemisphere off` is the flat light of before, for comparisons.

pub mod road;

use std::f32::consts::PI;

use bevy::prelude::*;
use bevy::render::globals::{SCENE_GLOBALS, SceneGlobals};
use ocw_sky::season::Ramp;
use ocw_world::Surface;
use ocw_world::light::columns::GroundKind;
use ocw_world::light::weather::{SurfaceWeather, linear};
use ocw_world::looks::ground_map::SatelliteMap;
use ocw_world::package::{Tile, WorldPackage};
use ocw_world::road_surface::RoadSurface;

use crate::RideView;
use crate::light_grid::{GridLight, LightGridUniform, VECTORS};
use crate::quality::{RenderQuality, ShadowFilter};
use crate::terrain_shadow::{ShadowWindow, TerrainShadowMap};
use crate::tunnel_lamps;
use crate::world_globals::WorldGlobals;
use road::RoadBelow;

/// How much of the twilight's blue the day's clear sky has: the light of
/// the whole sky, the bright haze at the horizon and round the sun with it,
/// is paler than the blue overhead (about 8,000 K).
pub const DAY_BLUE: f32 = 0.5;

/// How much of the sun's light on the ground the trees over it take at full
/// cover, and of the sky's.
pub const TREES_TAKE_SUN: f32 = 0.85;
pub const TREES_TAKE_SKY: f32 = 0.5;

/// A surface that faces down belongs to something that shades the ground
/// under it (an eave, a bridge, a crown): this share of the sun's light on
/// the ground does not reach a surface facing straight down.
pub const OWN_SHADE: f32 = 0.6;

/// The light from below comes from the ground about this far around (m):
/// things a few metres high get most of it from a few metres away, houses
/// and trees from tens of metres.
pub const GROUND_REACH_M: f32 = 35.0;

/// The ground's colour follows the rider's place in this time (s).
pub const EASE_S: f32 = 1.5;
/// A jump this far (a teleport, m) takes the new place's colour at once.
pub const JUMP_M: f64 = 200.0;

/// Cells of a tile's [`GroundColours`] per side (20 m in a 1 km tile).
const CELLS: usize = 50;

const LUMA: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);

/// What lights the scene besides the direct sun, in the renderer's units:
/// what a white, level, matt surface shines.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sources {
    /// The flat ambient light Bevy adds (`GlobalAmbientLight`'s colour times
    /// its brightness): the factors are shares of it.
    pub flat: Vec3,
    /// The light of the sky.
    pub sky: Vec3,
    /// The light of the sun or the moon on level ground, behind the clouds
    /// and without the mountains' shadow.
    pub sun: Vec3,
    /// The night brightness: no side gets less.
    pub floor: Vec3,
}

/// The ground around the rider.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ground {
    /// Its reflectance (linear).
    pub albedo: Vec3,
    /// The share of it under trees (0 – 1).
    pub trees: f32,
}

impl Default for Ground {
    /// Where no colour is known (a route without a world): the grass drawn
    /// there.
    fn default() -> Self {
        Self {
            albedo: Vec3::from(crate::terrain::grass()),
            trees: 0.0,
        }
    }
}

/// How much of the flat ambient light a surface gets, by colour
/// (`world_globals.wesl`: `sky_light`, `ground_light`, `ground_sun`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hemisphere {
    /// Facing up.
    pub sky: Vec3,
    /// Facing down, from ground the sun does not reach.
    pub ground: Vec3,
    /// What the sun adds to it.
    pub sun: Vec3,
}

impl Default for Hemisphere {
    /// The flat light.
    fn default() -> Self {
        Self {
            sky: Vec3::ONE,
            ground: Vec3::ONE,
            sun: Vec3::ZERO,
        }
    }
}

impl Hemisphere {
    pub fn new(s: &Sources, g: &Ground) -> Self {
        // No ambient light to take a share of.
        if s.flat.min_element() < 1e-9 {
            return Self::default();
        }
        let (ground, sun) = Self::sent_up(s, g);
        Self {
            sky: s.sky.max(s.floor) / s.flat,
            ground,
            sun,
        }
    }

    /// What ground of `g` sends back of the sky and of the sun.
    fn sent_up(s: &Sources, g: &Ground) -> (Vec3, Vec3) {
        let trees = g.trees.clamp(0.0, 1.0);
        let from_sky = g.albedo * s.sky * (1.0 - TREES_TAKE_SKY * trees);
        (
            from_sky.max(s.floor) / s.flat,
            g.albedo * s.sun * (1.0 - TREES_TAKE_SUN * trees) / s.flat,
        )
    }

    /// The factor on the ambient light of a surface with the normal's
    /// upward part `up` (−1 – 1), `sun` (0 – 1) the sun past the mountains
    /// there (`terrain_shadow::sky_light` in the shader).
    pub fn factor(&self, up: f32, sun: f32) -> Vec3 {
        let own_shade = 1.0 - OWN_SHADE * (-up).clamp(0.0, 1.0);
        self.lit(up, sun * own_shade)
    }

    /// [`Self::factor`] for a small thing that stands free (a rider, a
    /// car): it shades next to nothing of the ground that lights it, so
    /// without [`OWN_SHADE`] (`pbr_ambient::sky_light` in the shader).
    pub fn factor_free(&self, up: f32, sun: f32) -> Vec3 {
        self.lit(up, sun)
    }

    /// [`Self::factor_free`] at `p` with the normal `n` over `road`.
    pub fn factor_over(&self, road: &RoadBelow, p: Vec3, n: Vec3, sun: f32) -> Vec3 {
        let k = road.share(p, n);
        Self {
            ground: self.ground.lerp(road.ground, k),
            sun: self.sun.lerp(road.sun, k),
            ..*self
        }
        .lit(n.y, sun)
    }

    fn lit(&self, up: f32, sun: f32) -> Vec3 {
        (self.ground + self.sun * sun).lerp(self.sky, 0.5 * up + 0.5)
    }
}

/// The light model's ambient colour as the sky's own: its blue from the
/// twilight on, half of it by day (where the flat light is white), with the
/// same brightness.
pub fn sky_colour(ambient_rgb: [f32; 3]) -> [f32; 3] {
    let night = ocw_sky::light::light(-90.0, 0.0).ambient_rgb;
    let c = Vec3::from(ambient_rgb);
    let twilight = Vec3::from(night);
    let l = c.dot(LUMA);
    // 0 by day, 1 from the twilight on.
    let blue = ((1.0 - c.x) / (1.0 - twilight.x)).clamp(0.0, 1.0);
    let share = DAY_BLUE + (1.0 - DAY_BLUE) * blue;
    (Vec3::ONE.lerp(twilight / twilight.dot(LUMA), share) * l).to_array()
}

/// What the towns' warm light in the sky's `parts` makes of its colour `rgb`
/// (a factor by colour; the brightness stays): the light beyond the light
/// grid has the colour of the light in it ([`crate::light_grid::sky_of`]).
pub fn town_tint(parts: &ocw_sky::night::SkyParts, rgb: Vec3) -> Vec3 {
    let all = parts.sun + parts.moon + parts.stars + parts.town + parts.base;
    // By day and far from towns nothing changes, not by a bit.
    if parts.town <= 0.0 || all <= 0.0 || rgb.min_element() <= 0.0 {
        return Vec3::ONE;
    }
    let glow = Vec3::from(ocw_sky::night::glow_like(rgb.to_array()));
    Vec3::ONE.lerp(glow / rgb, parts.town / all)
}

/// The least displayed ambient light at the camera's `ev100`
/// (`ocw_sky::light::light`'s floor).
pub fn night_floor(night_floor: f32, ev100: f32) -> f32 {
    use ocw_sky::light::{DAY_AMBIENT, DAY_EV100};
    DAY_AMBIENT * night_floor.clamp(0.0, 1.0) * (ev100 - DAY_EV100).exp2()
}

/// The sun's light on level ground from its illuminance, colour and the
/// upward part of the direction to it.
pub fn on_level(lux: f32, rgb: Vec3, up: f32) -> Vec3 {
    rgb * (lux * up.max(0.0) / PI)
}

/// The ground's mean colours in a coarse grid over a tile, on its parent
/// entity.
#[derive(Component, Debug, Clone, PartialEq)]
pub struct GroundColours {
    /// The tile's corner in its package's metres (x, z), the cells' size.
    origin: Vec2,
    cell_m: f32,
    n: usize,
    /// Mean colour (sRGB) and tree cover (0 – 255).
    cells: Vec<[u8; 4]>,
    /// The ground's height (m).
    heights: Vec<f32>,
}

impl GroundColours {
    /// From the tile's land use, satellite map and season: the ground alone
    /// ([`ocw_world::looks::ground_map`]), without the canopy the terrain's
    /// colour map lays over the forests: the light geometry's ground (spec
    /// 4.6.6). The trees' shade comes with [`Ground::trees`].
    pub fn of(
        pkg: &WorldPackage,
        tile: &Tile,
        palette: Option<&[[f32; 3]]>,
        satellite: Option<&SatelliteMap>,
        season: Option<&ocw_sky::season::SeasonDay>,
    ) -> Option<Self> {
        let (lu, cells) = ocw_world::trees::tile_landuse(pkg, tile.key)?;
        let forest = ocw_world::trees::tile_forest(pkg, tile.key);
        let full = cells as usize;
        let n = CELLS.min(full);
        if n == 0 {
            return None;
        }
        let size = f64::from(pkg.tile_size_m);
        let o = tile.key.origin(size);
        let mut out = Self {
            origin: Vec2::new(o[0] as f32, o[1] as f32),
            cell_m: (size / n as f64) as f32,
            n,
            cells: Vec::with_capacity(n * n),
            heights: Vec::with_capacity(n * n),
        };
        let mut colours = ocw_world::looks::ground_map::GroundColours::new(
            pkg, tile, lu, cells, palette, satellite, season,
        )
        .without_canopy();
        // Four spots of each cell stand for it.
        let spots = |i: usize| [(4 * i + 1) * full / (4 * n), (4 * i + 3) * full / (4 * n)];
        for k in 0..n {
            for i in 0..n {
                let (mut rgb, mut trees) = (Vec3::ZERO, 0.0);
                for r in spots(k) {
                    for c in spots(i) {
                        let (colour, _) = colours.cell(c, r);
                        let b = colour.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                        rgb += Vec3::from(linear(b)) / 4.0;
                        let at = |i: usize, o: f64| o + (i as f64 + 0.5) * size / full as f64;
                        let density = forest
                            .and_then(|(f, fc)| f.at(tile.key, size, fc, at(c, o[0]), at(r, o[1])))
                            .map(|m| m.density);
                        let class = lu.classes[r * full + c];
                        trees +=
                            ocw_world::looks::season::measured_tree_cover(class, density) / 4.0;
                    }
                }
                let c = ocw_world::light::weather::bytes(rgb.to_array());
                out.cells
                    .push([c[0], c[1], c[2], (trees * 255.0).round() as u8]);
                let mid = |i: usize, o: f64| o + (i as f64 + 0.5) * f64::from(out.cell_m);
                let h = pkg.height(mid(i, o[0]), mid(k, o[1])).unwrap_or(0.0);
                out.heights.push(h as f32);
            }
        }
        Some(out)
    }

    /// The dry ground around `p` (the package's metres), from this tile
    /// alone.
    #[cfg(test)]
    pub(crate) fn around(&self, p: [f32; 2]) -> Option<Ground> {
        let mut m = Mean::default();
        self.add(None, Vec2::from(p), &mut m);
        m.ground(&SurfaceWeather::default())
    }

    /// Adds the cells around `p` (the package's metres) to `sum`, with the
    /// orthophoto drawn over them near the roads.
    fn add(&self, photo: Option<&PhotoColours>, p: Vec2, sum: &mut Mean) {
        let reach = 2.0 * GROUND_REACH_M;
        let at = (p - self.origin) / self.cell_m;
        let r = reach / self.cell_m;
        let last = self.n as f32;
        if at.x < -r || at.y < -r || at.x > last + r || at.y > last + r {
            return;
        }
        let range = |v: f32| {
            let lo = (v - r).floor().clamp(0.0, last) as usize;
            let hi = (v + r).ceil().clamp(0.0, last) as usize;
            lo..hi
        };
        for k in range(at.y) {
            for i in range(at.x) {
                let d = Vec2::new(i as f32 + 0.5, k as f32 + 0.5) - at;
                let w = weight(d.length() * self.cell_m) * self.cell_m * self.cell_m;
                let [r, g, b, trees] = self.cells[k * self.n + i];
                let mut rgb = Vec3::from(linear([r, g, b]));
                if let Some(photo) = photo {
                    let [r, g, b, a] = photo.0[(k * CELLS / self.n) * CELLS + i * CELLS / self.n];
                    rgb = rgb.lerp(Vec3::from(linear([r, g, b])), f32::from(a) / 255.0);
                }
                sum.rgb += rgb * w;
                sum.trees += f32::from(trees) / 255.0 * w;
                sum.height += self.heights[k * self.n + i] * w;
                sum.weight += w;
            }
        }
    }
}

/// The orthophoto's mean colours (sRGB) and its weight over the plain ground
/// in the cells of a tile's [`GroundColours`], on the same entity while the
/// photo is drawn on it ([`crate::ortho`]).
#[derive(Component, Debug, Clone, PartialEq)]
pub struct PhotoColours(std::sync::Arc<[[u8; 4]]>);

impl PhotoColours {
    /// From the photo's texture: its smallest level that has a pixel for
    /// every cell (the levels are means in linear light).
    pub fn of(photo: &crate::ortho::OrthoTexture) -> Self {
        let mut size = photo.size as usize;
        let mut level = &photo.levels[0];
        for l in &photo.levels[1..] {
            if size / 2 < CELLS {
                break;
            }
            (level, size) = (l, (size / 2).max(1));
        }
        let cells = (0..CELLS * CELLS).map(|at| {
            let range = |i: usize| {
                let lo = i * size / CELLS;
                lo..((i + 1) * size / CELLS).max(lo + 1)
            };
            let (mut rgb, mut weight, mut n) = (Vec3::ZERO, 0.0, 0.0);
            for z in range(at / CELLS) {
                for x in range(at % CELLS) {
                    let p = &level[(z * size + x) * 4..][..4];
                    // Where the photo does not reach, its pixels are a fill.
                    let w = f32::from(p[3]);
                    rgb += Vec3::from(linear([p[0], p[1], p[2]])) * w;
                    weight += w;
                    n += 1.0;
                }
            }
            let c = ocw_world::light::weather::bytes((rgb / weight.max(1.0)).to_array());
            [c[0], c[1], c[2], (weight / n).round() as u8]
        });
        Self(cells.collect())
    }
}

/// How much the ground `d` metres away counts: falls off softly to nothing
/// at twice [`GROUND_REACH_M`].
fn weight(d: f32) -> f32 {
    let r = d / GROUND_REACH_M;
    (1.0 - 0.25 * r * r).max(0.0).powi(3)
}

/// A weighted sum of ground cells.
#[derive(Default)]
struct Mean {
    rgb: Vec3,
    trees: f32,
    height: f32,
    weight: f32,
}

impl Mean {
    /// The mean ground with the weather on it.
    fn ground(&self, weather: &SurfaceWeather) -> Option<Ground> {
        if self.weight <= 0.0 {
            return None;
        }
        let k = 1.0 / self.weight;
        let c = ocw_world::light::weather::bytes((self.rgb * k).to_array());
        Some(Ground {
            albedo: Vec3::from(weather.ground(c, GroundKind::Land, self.height * k)),
            trees: self.trees * k,
        })
    }
}

/// The hemisphere light now.
#[derive(Resource, Debug, Clone, Default)]
pub struct HemisphereLight {
    /// `light.hemisphere off`.
    pub off: bool,
    /// `light.hemisphere world`: the riders, vehicles and other free things
    /// keep the flat light, as before they had this one.
    pub world_only: bool,
    /// Written by the sky ([`crate::sky`]); `None`: no sky state, the flat
    /// light.
    pub sources: Option<Sources>,
    /// The ground as the light has it.
    pub ground: Ground,
    /// The road under the rider: its place, and its colour and width as the
    /// light has them (they follow like the ground's).
    pub road: Option<Road>,
    /// Where it was taken (home metres).
    at: Option<[f64; 2]>,
}

/// The road under the rider as it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Road {
    /// A point on its middle line (drawn metres), its direction (x, z).
    pub at: Vec3,
    pub dir: Vec2,
    pub grade: f32,
    /// Half its width (m); 0: the ride is off the road.
    pub half_m: f32,
    /// Its reflectance (linear), with the rain on it.
    pub albedo: Vec3,
}

impl Road {
    /// The road under the local rider, its colours as the renderer draws
    /// them (`means`: the material library's by [`RoadSurface`]).
    fn under(
        view: &RideView,
        means: Option<&[[f32; 3]]>,
        weather: &SurfaceWeather,
    ) -> Option<Self> {
        let l = view.local()?;
        let track = view.track(l.id);
        let d = l.state.distance;
        let p = track.sample(d);
        let surface = track.surface_at(d);
        let library = match surface {
            Surface::Asphalt => Some(RoadSurface::Asphalt),
            Surface::Gravel => Some(RoadSurface::Gravel),
            // Off the road: the land.
            _ => None,
        };
        let colour = library
            .and_then(|s| means?.get(s as usize).copied())
            .unwrap_or_else(|| {
                let c = crate::world::surface_color(surface).to_linear();
                [c.red, c.green, c.blue]
            });
        let colour = ocw_world::light::weather::bytes(colour);
        let at = crate::to_vec3(p.position);
        Some(Self {
            at,
            dir: Vec2::new(p.direction[0] as f32, p.direction[1] as f32),
            grade: p.grade as f32,
            half_m: if library.is_some() {
                track.road_width_at(d) as f32 / 2.0
            } else {
                0.0
            },
            albedo: Vec3::from(weather.ground(colour, GroundKind::Road, at.y)),
        })
    }
}

impl HemisphereLight {
    /// The ground at the rider's place `p` is `now` (`None`: not known yet)
    /// and the road there `road`: follows them by `dt` seconds, or takes
    /// them at once at the start and after a jump.
    pub fn follow(&mut self, now: Option<Ground>, road: Option<Road>, p: [f64; 2], dt: f32) {
        let near = self
            .at
            .is_some_and(|a| (a[0] - p[0]).hypot(a[1] - p[1]) < JUMP_M);
        let k = if near {
            1.0 - (-dt / EASE_S).exp()
        } else {
            1.0
        };
        if let Some(now) = now {
            let g = &mut self.ground;
            g.albedo = g.albedo.lerp(now.albedo, k);
            g.trees += (now.trees - g.trees) * k;
            self.at = Some(p);
        }
        self.road = match (self.road, road) {
            (Some(was), Some(now)) => Some(Road {
                half_m: was.half_m + (now.half_m - was.half_m) * k,
                albedo: was.albedo.lerp(now.albedo, k),
                ..now
            }),
            _ => road,
        };
    }

    /// The road below the riders and cars as the shaders get it.
    pub fn road_now(&self) -> RoadBelow {
        let (Some(s), Some(r)) = (&self.sources, &self.road) else {
            return RoadBelow::default();
        };
        if self.off || s.flat.min_element() < 1e-9 {
            return RoadBelow::default();
        }
        let (ground, sun) = Hemisphere::sent_up(
            s,
            &Ground {
                albedo: r.albedo,
                trees: self.ground.trees,
            },
        );
        RoadBelow {
            at: r.at,
            dir: r.dir,
            half_m: r.half_m,
            grade: r.grade,
            ground,
            sun,
        }
    }

    /// What the shaders get.
    pub fn now(&self) -> Hemisphere {
        match &self.sources {
            Some(s) if !self.off => Hemisphere::new(s, &self.ground),
            _ => Hemisphere::default(),
        }
    }
}

/// Takes the ground around the rider and hands the light to the shaders
/// (after the sky: the shares belong to this frame's ambient light).
pub(crate) fn update(
    view: Option<Res<RideView>>,
    time: Res<Time>,
    tiles: Query<
        (&GroundColours, Option<&PhotoColours>, &Transform),
        Without<crate::tile_swap::IncomingTile>,
    >,
    world: Option<Res<crate::package::PackageWorld>>,
    library: Option<Res<crate::materials::MaterialLibrary>>,
    mut light: ResMut<HemisphereLight>,
    mut globals: ResMut<WorldGlobals>,
) {
    if let Some((view, p)) =
        (view.as_deref()).and_then(|v| Some((v, crate::package::rider_position(v)?)))
    {
        let mut mean = Mean::default();
        for (tile, photo, frame) in &tiles {
            let at = Vec3::new(p[0] as f32, 0.0, p[1] as f32);
            let q = frame.rotation.inverse() * (at - frame.translation);
            tile.add(photo, Vec2::new(q.x, q.z), &mut mean);
        }
        let weather = SurfaceWeather {
            wet: globals.weather.x,
            snow: globals.weather.z,
            ramp: Ramp {
                a: globals.season[0].x,
                b: globals.season[0].y,
            },
        };
        let means = library.as_deref().map(|l| &l.road_means[..]);
        let road = Road::under(view, means, &weather);
        // Without a world: the grass drawn there.
        let ground = mean.ground(&weather).or_else(|| {
            let g = Ground::default();
            let c = ocw_world::light::weather::bytes(g.albedo.to_array());
            let y = road.map_or(0.0, |r| r.at.y);
            world.is_none().then(|| Ground {
                albedo: Vec3::from(weather.ground(c, GroundKind::Land, y)),
                ..g
            })
        });
        light
            .bypass_change_detection()
            .follow(ground, road, p, time.delta_secs());
    }
    let h = light.now();
    let want = [h.sky, h.ground, h.sun].map(|v| v.extend(0.0));
    if [globals.sky_light, globals.ground_light, globals.ground_sun] != want {
        [globals.sky_light, globals.ground_light, globals.ground_sun] = want;
    }
}

/// Where the light grid's place and size begin in `globals.scene`
/// (`light_grid.wesl`).
pub const GRID_AT: usize = 32;

/// Where the tunnels' lamp-lit pieces begin ([`crate::tunnel_lamps`]).
pub const LAMPS_AT: usize = GRID_AT + VECTORS;

/// Where the road under the riders begins ([`road::RoadBelow`]).
pub const ROAD_AT: usize = LAMPS_AT + tunnel_lamps::VECTORS;

/// What of the light riders, vehicles and other free things get
/// (`globals.scene[0].w`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreeLight {
    /// The flat one.
    Flat = 0,
    /// The sky's and the ground's.
    Hemisphere = 1,
    /// The light grid's too.
    Grid = 2,
}

/// What `pbr_ambient.wesl` reads (`globals.scene`): the sky's light (w:
/// [`FreeLight`]), the ground's, the sun's on the ground; the mountains'
/// shadow around the rider ([`ShadowWindow`]: its first node's x, z, 1 / the
/// cell, 1 on), then its nodes, two in a vector. From [`GRID_AT`] on the
/// light grid ([`LightGridUniform`]), which the world's own materials read
/// there too, then the lamp-lit tunnels ([`crate::tunnel_lamps`]) and the
/// road under the riders ([`RoadBelow`]).
pub fn scene_globals(
    world: &WorldGlobals,
    shadow: Option<&ShadowWindow>,
    grid: &LightGridUniform,
    lamps: &[Vec4; tunnel_lamps::VECTORS],
    road: &RoadBelow,
    free: FreeLight,
) -> SceneGlobals {
    let mut out = [Vec4::ZERO; SCENE_GLOBALS];
    out[GRID_AT..GRID_AT + VECTORS].copy_from_slice(&grid.vectors());
    out[LAMPS_AT..LAMPS_AT + lamps.len()].copy_from_slice(lamps);
    out[ROAD_AT..ROAD_AT + road::VECTORS].copy_from_slice(&road.vectors());
    out[0] = world.sky_light.truncate().extend(free as u8 as f32);
    out[1] = world.ground_light;
    out[2] = world.ground_sun;
    if let Some(s) = shadow {
        out[3] = Vec4::new(s.origin.x, s.origin.y, 1.0 / s.cell_m, 1.0);
        for (v, two) in out[4..].iter_mut().zip(s.nodes.chunks(2)) {
            let [a, b] = [two[0], two.get(1).copied().unwrap_or_default()];
            *v = Vec4::new(a[0], a[1], b[0], b[1]);
        }
    }
    SceneGlobals(out)
}

/// Hands the frame's light to the plain materials and the light grid's place
/// to all (after the world globals have the light and the shadow's transform
/// and the grid has moved: its texels go to the card in this frame too).
#[allow(clippy::too_many_arguments)] // a Bevy system
pub(crate) fn share(
    view: Option<Res<RideView>>,
    world: Res<WorldGlobals>,
    map: Res<TerrainShadowMap>,
    light: Res<HemisphereLight>,
    grid: Res<LightGridUniform>,
    switch: Option<Res<GridLight>>,
    filter: Option<Res<ShadowFilter>>,
    quality: Option<Res<RenderQuality>>,
    vr: Option<Res<crate::vr::VrConfig>>,
    tunnels: Option<Res<crate::tunnel::Tunnels>>,
    mut scene: ResMut<SceneGlobals>,
) {
    let free = if light.world_only {
        FreeLight::Flat
    } else if switch.is_some_and(|s| s.world_only) {
        FreeLight::Hemisphere
    } else {
        FreeLight::Grid
    };
    let at = view.as_deref().and_then(crate::package::rider_position);
    let window = at.and_then(|p| map.window(p));
    let lamps = match (tunnels, view.as_deref().and_then(RideView::local)) {
        // (The grid's light ends at them, and the daylight of a portal that
        // stands in a tunnel, `tunnel_lit.wesl`.)
        (Some(t), Some(l)) => {
            let p = view
                .as_deref()
                .map(|v| v.track(l.id).sample(l.state.distance).position);
            t.lamp_light(crate::to_vec3(p.unwrap_or_default()))
        }
        _ => [Vec4::ZERO; tunnel_lamps::VECTORS],
    };
    let mut next = scene_globals(
        &world,
        window.as_ref(),
        &grid,
        &lamps,
        &light.road_now(),
        free,
    );
    if let (Some(filter), Some(quality)) = (filter, quality) {
        let desktop_ride = !cfg!(target_arch = "wasm32")
            && vr.is_none()
            && view.as_deref().and_then(RideView::local).is_some();
        // The ground's colour occupies xyz. w is the ride's sun filter.
        next.0[1].w = filter.shader_value(quality.0.level, desktop_ride);
    }
    scene.set_if_neq(next);
}

/// The module of Bevy's ambient light.
const BEVY_AMBIENT: &str = "bevy_pbr::render::pbr_ambient";

/// Puts `pbr_ambient.wesl` in the place of Bevy's own, in the frame Bevy's
/// arrives and before the renderer has seen it. (Not in the embedded files
/// as the sky's shader: Bevy starts loading this one while its plugins are
/// built, so which one is read would be a race.) Every plugin whose shader
/// reads it adds it – the riders' and bikes' material too, which the
/// workshop app draws without the world's renderers –; once is enough.
pub(crate) struct AmbientLightPlugin;

impl Plugin for AmbientLightPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SceneGlobals>()
            .add_systems(PostUpdate, take_over.before(bevy::asset::AssetEventSystems));
    }
}

pub(crate) fn replace_bevys_ambient_light(app: &mut App) {
    if !app.is_plugin_added::<AmbientLightPlugin>() {
        app.add_plugins(AmbientLightPlugin);
    }
}

fn take_over(shaders: Option<ResMut<Assets<Shader>>>, mut done: Local<bool>) {
    let Some(mut shaders) = shaders.filter(|_| !*done) else {
        return;
    };
    let bevys = shaders
        .iter()
        .find(|(_, s)| crate::shader_ready::registers(s, BEVY_AMBIENT))
        .map(|(id, s)| (id, s.path.clone()));
    if let Some((id, path)) = bevys {
        let ours = Shader::from_wesl(include_str!("pbr_ambient.wesl"), path);
        *done = shaders.insert(id, ours).is_ok();
    }
}

pub(crate) fn register(app: &mut App) {
    use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.init_resource::<HemisphereLight>()
        .init_resource::<WorldGlobals>();
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("light.hemisphere")
            .about("The ambient light from the sky above and the ground below (spec 4.6.7): on (default), off (the same from everywhere) or world (riders, vehicles and the like as with off), for comparisons; without arguments: what it is now")
            .arg(clap::Arg::new("state").value_parser(["on", "off", "world"])),
        |world, m| {
            let mut light = world.resource_mut::<HemisphereLight>();
            if let Some(s) = m.get_one::<String>("state") {
                light.off = s == "off";
                light.world_only = s == "world";
            }
            let (h, g) = (light.now(), light.ground);
            let rgb = |c: Vec3| format!("{:.2} {:.2} {:.2}", c.x, c.y, c.z);
            // A rider's face and chin on the road.
            let below = light.road_now();
            let chin = below.at + Vec3::Y * 1.5;
            let ahead = Vec3::new(below.dir.x, 0.0, below.dir.y);
            let over = |n: Vec3| rgb(h.factor_over(&below, chin, n, 1.0));
            let road = light.road.map_or("no road".into(), |r| {
                format!(
                    "road {} (linear), {:.1} m wide: a rider's face {}, chin {}",
                    rgb(r.albedo),
                    2.0 * r.half_m,
                    over(ahead),
                    over(Vec3::NEG_Y)
                )
            });
            Ok(format!(
                "hemisphere light {}: facing up {}, sideways {}, down {} of the flat light; ground {} (linear), {:.0} % under trees; {road}",
                match (light.off, light.world_only) {
                    (true, _) => "off",
                    (_, true) => "on for the world only",
                    _ => "on",
                },
                rgb(h.factor(1.0, 1.0)),
                rgb(h.factor(0.0, 1.0)),
                rgb(h.factor(-1.0, 1.0)),
                rgb(g.albedo),
                g.trees * 100.0
            ))
        },
    ));
}

#[cfg(test)]
#[path = "hemisphere/tests.rs"]
pub(crate) mod tests;
