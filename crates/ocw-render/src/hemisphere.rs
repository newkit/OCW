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
//!   ground keeps its brightness.
//! - **From below:** what the ground sends back of the sky and of the sun
//!   (or the moon). Its colour is the drawn ground's around the rider
//!   (land use and satellite map: [`GroundColours`]; the orthophoto near the
//!   roads: [`PhotoColours`]), with the rain's and the snow's change on it ([`SurfaceWeather`]); it follows the rider in
//!   [`EASE_S`], so it never jumps. The sun's part ends in the mountains'
//!   shadow, at each surface by itself.
//! - **The night brightness** (`display.night_brightness`) stays the least
//!   light from below as from above.
//!
//! [`Sources`] is the one place the sky's and the ground's light come in.
//! Near the rider the light grid ([`crate::light_grid`]) takes its place,
//! where it is on.
//!
//! `light.hemisphere off` is the flat light of before, for comparisons.

use std::f32::consts::PI;

use bevy::prelude::*;
use ocw_sky::season::Ramp;
use ocw_world::light::columns::GroundKind;
use ocw_world::light::weather::{SurfaceWeather, linear};
use ocw_world::looks::ground_map::SatelliteMap;
use ocw_world::package::{Tile, WorldPackage};

use crate::RideView;
use crate::world_globals::WorldGlobals;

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
    /// A meadow, where no colour is known (a route without a world).
    fn default() -> Self {
        Self {
            albedo: Vec3::from(linear([102, 148, 69])),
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
        let trees = g.trees.clamp(0.0, 1.0);
        let from_sky = g.albedo * s.sky * (1.0 - TREES_TAKE_SKY * trees);
        Self {
            sky: s.sky.max(s.floor) / s.flat,
            ground: from_sky.max(s.floor) / s.flat,
            sun: g.albedo * s.sun * (1.0 - TREES_TAKE_SUN * trees) / s.flat,
        }
    }

    /// The factor on the ambient light of a surface with the normal's
    /// upward part `up` (−1 – 1), `sun` (0 – 1) the sun past the mountains
    /// there (`terrain_shadow::sky_light` in the shader).
    pub fn factor(&self, up: f32, sun: f32) -> Vec3 {
        let own_shade = 1.0 - OWN_SHADE * (-up).clamp(0.0, 1.0);
        let below = self.ground + self.sun * sun * own_shade;
        below.lerp(self.sky, 0.5 * up + 0.5)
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
    /// Written by the sky ([`crate::sky`]); `None`: no sky state, the flat
    /// light.
    pub sources: Option<Sources>,
    /// The ground as the light has it.
    pub ground: Ground,
    /// Where it was taken (home metres).
    at: Option<[f64; 2]>,
}

impl HemisphereLight {
    /// The ground at the rider's place `p` is `now`: follows it by `dt`
    /// seconds, or takes it at once at the start and after a jump.
    pub fn follow(&mut self, now: Ground, p: [f64; 2], dt: f32) {
        let near = self
            .at
            .is_some_and(|a| (a[0] - p[0]).hypot(a[1] - p[1]) < JUMP_M);
        let k = if near {
            1.0 - (-dt / EASE_S).exp()
        } else {
            1.0
        };
        let g = &mut self.ground;
        g.albedo = g.albedo.lerp(now.albedo, k);
        g.trees += (now.trees - g.trees) * k;
        self.at = Some(p);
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
    mut light: ResMut<HemisphereLight>,
    mut globals: ResMut<WorldGlobals>,
) {
    if let Some(p) = view.as_deref().and_then(crate::package::rider_position) {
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
        if let Some(ground) = mean.ground(&weather) {
            light
                .bypass_change_detection()
                .follow(ground, p, time.delta_secs());
        }
    }
    let h = light.now();
    let want = [h.sky, h.ground, h.sun].map(|v| v.extend(0.0));
    if [globals.sky_light, globals.ground_light, globals.ground_sun] != want {
        [globals.sky_light, globals.ground_light, globals.ground_sun] = want;
    }
}

pub(crate) fn register(app: &mut App) {
    use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.init_resource::<HemisphereLight>()
        .init_resource::<WorldGlobals>();
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("light.hemisphere")
            .about("The ambient light from the sky above and the ground below (spec 4.6.7): on (default) or off (the same from everywhere, for comparisons); without arguments: what it is now")
            .arg(clap::Arg::new("state").value_parser(["on", "off"])),
        |world, m| {
            let mut light = world.resource_mut::<HemisphereLight>();
            if let Some(s) = m.get_one::<String>("state") {
                light.off = s == "off";
            }
            let (h, g) = (light.now(), light.ground);
            let rgb = |c: Vec3| format!("{:.2} {:.2} {:.2}", c.x, c.y, c.z);
            Ok(format!(
                "hemisphere light {}: facing up {}, sideways {}, down {} of the flat light; ground {} (linear), {:.0} % under trees",
                if light.off { "off" } else { "on" },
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
