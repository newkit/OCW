//! The levels of detail meet without a line, and the Earth is round (spec
//! 4.7.4 Q12): one render distance sets how far each level reaches
//! ([`ocw_world::lod::Reach`]: the level-0 ring, L1 or a package's far
//! terrain, L2, L3), and every switch is blended – the finer level's
//! vertices morph to the coarser surface over the last 15 % of its reach,
//! the pixels cross-fade over the same band, the boundary is round
//! (`lod_blend.wesl`; `ocw_world::lod::blend` is its CPU twin). The
//! Earth's curvature lowers every vertex of the terrain, the far view, the
//! water, the roads, the houses and the trees (`curved.wesl`).
//!
//! - [`LodBlend`]: the reaches drawn now, from the render distance the fog
//!   shows ([`ShownView`], eased) and the ring of level-0 tiles around the
//!   focus (it grows with the camera's height, `flight_world::flight_radius`).
//! - The far material's variants ([`FarVariants`]): by level and whether
//!   the square fades in (the finer level is drawn over it) or out (the
//!   coarser level is under it); `far_view` and `far_terrain` choose one
//!   per square.
//! - The level-0 tiles' terrain materials take the ring's band, and fade
//!   out only where a far level is under them ([`CoarseUnder`]).
//!
//! `far.blend off` draws the hard switches of before (comparisons).

use std::collections::{HashMap, HashSet};

use bevy::asset::{AssetPath, embedded_path};
use bevy::prelude::*;
use bevy::shader::ShaderRef;
use ocw_world::lod::Reach;
use ocw_world::lod::blend::LEVEL0_M;

use crate::far_terrain::{FarMaterial, far_material};
use crate::ground::TerrainMaterial;
use crate::package::{PackageWorld, StreamRadius, TileId, TileStreamer};

/// The reaches drawn now and the switches of `far.blend` / `far.l1-range`.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct LodBlend {
    pub reach: Reach,
    /// The level-0 tiles around the eye that are there, while a far square
    /// over them lacks its finer level (else none).
    pub ground: GroundMask,
    /// `far.blend off`: the hard switches of before (comparisons): no
    /// geomorph, no cross-fade, square boundaries.
    pub off: bool,
    /// `far.l1-range KM`: L1's reach set by hand (tests and comparisons).
    pub l1_override_m: Option<f64>,
    /// `far.weather-fog clear`: the weather's clear air (40 – 400 km, spec
    /// 4.7.4 Q13 (b)) is not applied, only a real haze, mist or rain
    /// (comparisons and the far view's scenes).
    pub clear_air: bool,
}

impl Default for LodBlend {
    fn default() -> Self {
        Self {
            reach: Reach::new(None, LEVEL0_M),
            ground: GroundMask::default(),
            off: false,
            l1_override_m: None,
            clear_air: false,
        }
    }
}

/// Level-0 tiles in a row of a [`GroundMask`]: the eye's and five to each
/// side (a ride has three at most; a high flight's outermost are left out).
pub const GROUND_TILES: i32 = 11;
/// How far a coarse square reaches in over the loaded ground's edge, as a
/// share of the distance from the eye: from … to by the pixel's noise, so
/// it fades and no gap shows between the two surfaces. At the rider's
/// wheels it is nothing.
pub const GROUND_EDGE: [f64; 2] = [0.02, 0.15];

/// Which level-0 tiles around the eye are drawn (spec 4.7.4 *The far view
/// leaves the rider's ground free*): a far square whose finer level has not
/// come leaves the pixels over them out. `far.wesl` has the same test
/// (`lod_blend::on_ground`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GroundMask {
    /// The north-west corner of the first tile (home metres).
    pub origin: [f64; 2],
    /// A tile's side (m; 0: no tile).
    pub size: f64,
    /// A bit per tile, row by row.
    pub bits: [u32; 4],
}

impl GroundMask {
    /// The tiles with their north-west corner at `corners` (home metres,
    /// all on one lattice of `size`; one that is not is left out) around
    /// `eye`.
    pub fn new(corners: impl IntoIterator<Item = [f64; 2]>, size: f64, eye: [f64; 2]) -> Self {
        let mut corners = corners.into_iter().peekable();
        let Some(&first) = corners.peek().filter(|_| size > 0.0) else {
            return Self::default();
        };
        let half = f64::from(GROUND_TILES / 2);
        let origin =
            [0, 1].map(|i| first[i] + (((eye[i] - first[i]) / size).floor() - half) * size);
        let mut out = Self {
            origin,
            size,
            bits: [0; 4],
        };
        for c in corners {
            let at = [0, 1].map(|i| (c[i] - origin[i]) / size);
            if at.iter().any(|v| (v - v.round()).abs() * size > 1.0) {
                continue;
            }
            if let Some(n) = Self::index(at.map(|v| v.round() as i32)) {
                out.bits[n / 32] |= 1 << (n % 32);
            }
        }
        out
    }

    fn index(at: [i32; 2]) -> Option<usize> {
        let within = |v| (0..GROUND_TILES).contains(&v);
        (within(at[0]) && within(at[1])).then_some((at[1] * GROUND_TILES + at[0]) as usize)
    }

    /// Whether a tile lies at `p` (home metres).
    pub fn covers(&self, p: [f64; 2]) -> bool {
        self.size > 0.0
            && Self::index([0, 1].map(|i| ((p[i] - self.origin[i]) / self.size).floor() as i32))
                .is_some_and(|n| self.bits[n / 32] >> (n % 32) & 1 == 1)
    }

    /// Whether a tile overlaps `rect` (x0, z0, x1, z1).
    pub fn touches(&self, rect: [f64; 4]) -> bool {
        let tiles = GROUND_TILES * GROUND_TILES;
        self.size > 0.0
            && (0..tiles as usize).any(|n| {
                let at = [n as i32 % GROUND_TILES, n as i32 / GROUND_TILES];
                let [x, z] = [0, 1].map(|i| self.origin[i] + f64::from(at[i]) * self.size);
                self.bits[n / 32] >> (n % 32) & 1 == 1
                    && x < rect[2]
                    && x + self.size > rect[0]
                    && z < rect[3]
                    && z + self.size > rect[1]
            })
    }

    /// Whether a coarse square leaves out its pixel with `noise` at `p`,
    /// seen from `eye`: a tile is there and at the edge's width to every
    /// side ([`GROUND_EDGE`]).
    pub fn leaves_out(&self, p: [f64; 2], eye: [f64; 2], noise: f64) -> bool {
        let d = (p[0] - eye[0]).hypot(p[1] - eye[1]);
        let o = d * (GROUND_EDGE[0] + (GROUND_EDGE[1] - GROUND_EDGE[0]) * noise);
        [[0.0, 0.0], [o, 0.0], [-o, 0.0], [0.0, o], [0.0, -o]]
            .iter()
            .all(|q| self.covers([p[0] + q[0], p[1] + q[1]]))
    }

    /// The mask as `far.wesl` takes it (the side 0: off).
    pub fn uniform(&self) -> (Vec4, UVec4) {
        let [x, z] = self.origin;
        (
            Vec4::new(x as f32, z as f32, self.size as f32, 0.0),
            UVec4::from_array(self.bits),
        )
    }
}

/// A band as the shaders take it (off: below 0).
fn band(on: bool, end: f64) -> Vec2 {
    if on && end > 0.0 {
        let (a, b) = Reach::band(end);
        Vec2::new(a as f32, b as f32)
    } else {
        Vec2::splat(-1.0)
    }
}

impl LodBlend {
    /// Whether L3 is drawn (the render distance reaches beyond L2).
    pub fn l3_on(&self) -> bool {
        self.reach.l3_m > 0.0
    }

    /// The terrain material's `lod` (spec 4.7.4 Q12): the geomorph over the
    /// ring's band, and the fade out over it where a far level is under
    /// the tile (`coarse`).
    pub fn terrain_lod(&self, coarse: bool) -> Vec4 {
        let m = band(!self.off, self.reach.level0_m);
        let o = band(!self.off && coarse, self.reach.level0_m);
        Vec4::new(m.x, m.y, o.x, o.y)
    }

    /// The far material's `lod` and `lod_out` for a variant.
    pub fn far_lod(&self, v: FarVariant) -> (Vec4, Vec2) {
        let on = !self.off;
        let r = &self.reach;
        // The geomorph to the next coarser level on the same grid.
        let morph = match v.kind {
            FarKind::L1 => band(on, r.l1_m),
            FarKind::L2 => band(on && self.l3_on(), r.l2_m),
            FarKind::Package | FarKind::L3 => band(false, 0.0),
        };
        let finer = match v.kind {
            FarKind::Package | FarKind::L1 => r.level0_m,
            FarKind::L2 => r.l1_m,
            FarKind::L3 => r.l2_m,
        };
        let inner = band(on && v.inner, finer);
        let own = match v.kind {
            FarKind::L1 => r.l1_m,
            FarKind::L2 => r.l2_m,
            FarKind::Package | FarKind::L3 => 0.0,
        };
        let outer = band(on && v.outer, own);
        (Vec4::new(morph.x, morph.y, inner.x, inner.y), outer)
    }

    /// Sets the far material's blend for a variant.
    fn set_look(&self, look: &mut crate::far_terrain::FarLook, v: FarVariant) {
        let (lod, out) = self.far_lod(v);
        look.lod = lod;
        look.lod_out = Vec4::new(out.x, out.y, 0.0, 0.0);
        let ground = if v.ground && !self.off {
            self.ground
        } else {
            GroundMask::default()
        };
        (look.ground, look.ground_tiles) = ground.uniform();
    }
}

/// The render distance the fog shows now (eased; `far_terrain::package_view`
/// sets it): `None` unlimited (400 km); the far plane and how far the fog
/// lets one see (m).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
pub struct ShownView {
    pub view_m: Option<f32>,
    pub far_m: f32,
    pub fog_reach_m: f32,
}

/// Which far level a far mesh is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FarKind {
    /// A package's far terrain (100 m; beside or instead of L1).
    Package,
    L1,
    L2,
    L3,
}

impl FarKind {
    pub fn of(level: ocw_world::lod::Level) -> Self {
        match level {
            ocw_world::lod::Level::L1 => Self::L1,
            ocw_world::lod::Level::L2 => Self::L2,
            ocw_world::lod::Level::L3 => Self::L3,
        }
    }
}

/// A far material: the level and whether it fades in (`inner`: the finer
/// level is drawn over the square) and out (`outer`: the coarser level is
/// under it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FarVariant {
    pub kind: FarKind,
    pub inner: bool,
    pub outer: bool,
    /// The finer far level is missing, level-0 tiles are there: the square
    /// leaves the ground they cover to them ([`LodBlend::ground`]).
    pub ground: bool,
}

/// The far material's variants (at most 20), their uniforms kept with
/// [`LodBlend`].
#[derive(Resource, Default)]
pub struct FarVariants {
    map: HashMap<FarVariant, Handle<FarMaterial>>,
    /// The blend their uniforms were set for.
    synced: Option<LodBlend>,
}

impl FarVariants {
    /// The material of `v` (made the first time).
    pub fn get(
        &mut self,
        assets: &mut Assets<FarMaterial>,
        v: FarVariant,
        blend: &LodBlend,
    ) -> Handle<FarMaterial> {
        self.map
            .entry(v)
            .or_insert_with(|| {
                let mut m = far_material();
                blend.set_look(&mut m.extension.look, v);
                assets.add(m)
            })
            .clone()
    }

    /// Forgets the materials (a test's fresh world).
    pub fn clear(&mut self) {
        self.map.clear();
        self.synced = None;
    }
}

/// The level-0 tiles a far level is under (they fade out over the ring's
/// band, spec 4.7.4 Q12): a package's far tile of the same key, or a drawn
/// L1 square of the pyramid.
#[derive(Resource, Debug, Default, Clone)]
pub struct CoarseUnder {
    pub far: HashSet<TileId>,
    pub pyramid: HashSet<TileId>,
}

impl CoarseUnder {
    pub fn contains(&self, id: &TileId) -> bool {
        self.far.contains(id) || self.pyramid.contains(id)
    }
}

/// `curved.wesl` (the Earth's curvature) as a material's vertex shader;
/// Bevy's default with the bisect switch `plain`.
pub fn curved_vertex(plain: bool) -> ShaderRef {
    crate::switches::shader_or_default(
        plain,
        ShaderRef::Path(
            AssetPath::from_path_buf(embedded_path!("curved.wesl")).with_source("embedded"),
        ),
    )
}

/// The level-0 ring's round boundary (m) for a ring of `radius` tiles of
/// `tile_m`: inside the loaded square wherever the focus stands in its
/// tile (less a margin for the chase camera).
pub fn level0_reach(radius: i32, tile_m: f64) -> f64 {
    (f64::from(radius.max(1)) * tile_m - 0.1 * tile_m).max(300.0)
}

/// Works out [`LodBlend`] for this frame: the render distance the fog
/// shows and the ring around the focus (riding: the render distance's
/// ring; flying: wider with the height).
pub(crate) fn update_lod_blend(
    world: Option<Res<PackageWorld>>,
    view: Option<Res<crate::RideView>>,
    radius: Option<Res<StreamRadius>>,
    flight_max: Option<Res<crate::package::FlightRadiusMax>>,
    shown: Option<Res<ShownView>>,
    mut blend: ResMut<LodBlend>,
) {
    let tile_m = world
        .as_deref()
        .and_then(|w| w.set.home().package())
        .map_or(1000.0, |p| f64::from(p.tile_size_m));
    let ring = view.as_deref().and_then(|v| {
        let mut focus = crate::flight_world::stream_focus(v)?;
        let riding = v.flight.is_none() && v.guided_camera.is_none();
        if let Some(r) = radius.as_deref() {
            r.cap(&mut focus, riding);
        }
        flight_max
            .as_deref()
            .copied()
            .unwrap_or_default()
            .cap(&mut focus, riding);
        Some(focus.radius)
    });
    let level0 = ring.map_or(LEVEL0_M, |r| level0_reach(r, tile_m));
    let view_m = shown.as_deref().and_then(|s| s.view_m).map(f64::from);
    let mut reach = Reach::new(view_m, level0);
    if let Some(l1) = blend.l1_override_m {
        reach.l1_m = l1.max(level0 + 500.0);
        reach.l2_m = reach.l2_m.max(reach.l1_m / 0.85 + 500.0);
        if reach.l3_m > 0.0 {
            reach.l3_m = reach.l3_m.max(reach.l2_m / 0.85 + 500.0);
        }
    }
    let reach = reach.rounded(50.0);
    if blend.reach != reach {
        blend.reach = reach;
    }
}

/// Keeps the far material variants' uniforms with [`LodBlend`].
pub(crate) fn sync_far_variants(
    blend: Res<LodBlend>,
    mut variants: ResMut<FarVariants>,
    assets: Option<ResMut<Assets<FarMaterial>>>,
) {
    let Some(mut assets) = assets else { return };
    if variants.synced == Some(*blend) {
        return;
    }
    variants.synced = Some(*blend);
    for (v, h) in &variants.map {
        if let Some(mut m) = assets.get_mut(h) {
            blend.set_look(&mut m.extension.look, *v);
        }
    }
}

/// Hands each level-0 tile's terrain material the ring's band (and the
/// fade out where a far level is under it).
pub(crate) fn sync_terrain_lod(
    blend: Res<LodBlend>,
    streamer: Res<TileStreamer>,
    coarse: Res<CoarseUnder>,
    assets: Option<ResMut<Assets<TerrainMaterial>>>,
) {
    let Some(mut assets) = assets else { return };
    // (A replaced tile's old terrain too while it is still drawn.)
    let old = streamer
        .swaps
        .iter()
        .filter_map(|(id, s)| s.old_terrain.as_ref().map(|h| (id, h)));
    for (id, h) in streamer.terrain.iter().chain(old) {
        let want = blend.terrain_lod(coarse.contains(id));
        if assets.get(h).is_some_and(|m| m.extension.look.lod != want)
            && let Some(mut m) = assets.get_mut(h)
        {
            m.extension.look.lod = want;
        }
    }
}

/// `far.blend [on|off]`.
fn register_commands(app: &mut App) {
    use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("far.blend")
            .about("The blended level switches (spec 4.7.4 Q12): on (default: geomorph, cross-fade, round boundaries) or off (the hard switches of before, for comparisons); without an argument: the reaches drawn now")
            .arg(clap::Arg::new("state").value_parser(["on", "off"])),
        |world, m| {
            let mut b = world.get_resource_or_insert_with(LodBlend::default);
            if let Some(s) = m.get_one::<String>("state") {
                b.off = s == "off";
            }
            let r = b.reach;
            Ok(format!(
                "far blend {}: render distance {:.0} km; level-0 ring to {:.2} km, L1 to {:.1} km, L2 to {:.1} km, {}; bands the last 15 %; curvature at the far plane {:.0} m",
                if b.off { "off" } else { "on" },
                r.view_m / 1000.0,
                r.level0_m / 1000.0,
                r.l1_m / 1000.0,
                r.l2_m / 1000.0,
                if r.l3_m > 0.0 {
                    format!("L3 to {:.0} km", r.l3_m / 1000.0)
                } else {
                    "no L3".into()
                },
                ocw_world::lod::blend::curvature_drop(r.view_m)
            ))
        },
    ));
}

/// `far.weather-fog [clear|on]`.
fn register_weather_fog(app: &mut App) {
    use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("far.weather-fog")
            .about("The weather's fog over the far view (spec 4.7.4 Q13 (b)): on (default: the weather's clear air, e.g. clear 150 km, very clear 300 km) or clear (clear air is not applied, only a real haze, mist or rain – the far view to the render distance)")
            .arg(clap::Arg::new("state").value_parser(["on", "clear"])),
        |world, m| {
            let mut b = world.get_resource_or_insert_with(LodBlend::default);
            if let Some(s) = m.get_one::<String>("state") {
                b.clear_air = s == "clear";
            }
            Ok(format!(
                "weather fog over the far view: {}",
                if b.clear_air {
                    "clear (the weather's clear air not applied)"
                } else {
                    "on (the weather's clear air applies)"
                }
            ))
        },
    ));
}

/// The blend's part of the package plugin.
pub(crate) fn plugin(app: &mut App) {
    app.init_resource::<LodBlend>()
        .init_resource::<ShownView>()
        .init_resource::<FarVariants>()
        .init_resource::<CoarseUnder>();
    register_commands(app);
    register_weather_fog(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression (Q12 scenes, 2026-12-06): `lod_blend.wesl` imported
    /// `bevy_pbr::mesh_view_bindings`, the WGSL `#import` path, which Bevy's
    /// WESL resolver does not know – every terrain, far and see-through
    /// pipeline then failed to compile and the ground vanished while the
    /// unit tests passed. WESL shaders reach those modules under
    /// `bevy_pbr::render::…`.
    #[test]
    fn wesl_shaders_import_bevy_pbr_by_its_wesl_path() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut checked = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "wesl") {
                let text = std::fs::read_to_string(&path).unwrap();
                for line in text.lines().map(str::trim_start) {
                    assert!(
                        !line.starts_with("import bevy_pbr::mesh_"),
                        "{}: {line} (use bevy_pbr::render::…)",
                        path.display()
                    );
                }
                checked += 1;
            }
        }
        assert!(checked >= 3, "found the shaders");
        let lib = std::fs::read_to_string(dir.join("lod_blend.wesl")).unwrap();
        assert!(lib.contains("import bevy_pbr::render::mesh_view_bindings::view;"));
    }

    /// The loaded tiles, one by one: only the missing one's ground stays
    /// to the coarse square, also with the eye right beside it, and the
    /// shader has the same numbers.
    #[test]
    fn the_ground_mask_leaves_out_exactly_the_loaded_tiles() {
        let corners = |gap: [i32; 2]| {
            (-3..=3)
                .flat_map(|x| (-3..=3).map(move |z| [x, z]))
                .filter(move |k| *k != gap)
                .map(|k| k.map(|v| f64::from(v) * 1000.0 + 250.0))
        };
        // The eye 20 m from the missing tile's edge.
        let eye = [1230.0, 700.0];
        let m = GroundMask::new(corners([1, 0]), 1000.0, eye);
        assert_eq!(m.bits.iter().map(|b| b.count_ones()).sum::<u32>(), 48);
        for noise in [0.0, 0.5, 0.99] {
            assert!(m.leaves_out(eye, eye, noise), "under the eye");
            assert!(m.leaves_out([1100.0, 700.0], eye, noise));
            assert!(!m.leaves_out([1251.0, 700.0], eye, noise), "the gap");
            assert!(!m.leaves_out([1750.0, 700.0], eye, noise), "the gap");
            assert!(m.leaves_out([2900.0, 700.0], eye, noise), "beyond it");
            assert!(!m.leaves_out([5000.0, 700.0], eye, noise), "never loaded");
        }
        assert!(m.touches([1300.0, 300.0, 9000.0, 900.0]));
        assert!(!m.touches([1300.0, 300.0, 2200.0, 900.0]), "the gap alone");
        assert!(!m.touches([4300.0, 0.0, 9000.0, 900.0]));
        // Nothing loaded, or a tile off the lattice.
        let none = GroundMask::new([], 1000.0, eye);
        assert!(!none.covers(eye) && !none.touches([-1e6, -1e6, 1e6, 1e6]));
        let odd = GroundMask::new([[0.0, 0.0], [1400.0, 0.0]], 1000.0, [500.0, 500.0]);
        assert!(odd.covers([500.0, 500.0]) && !odd.covers([1500.0, 500.0]));
        let src = include_str!("lod_blend.wesl");
        assert!(src.contains(&format!("const GROUND_TILES: i32 = {GROUND_TILES};")));
        let [a, b] = GROUND_EDGE;
        assert!(src.contains(&format!("mix({a:?}, {b:?}, n)")));
    }

    /// The shader's constant is the CPU's curvature (spec 4.7.4 Q12).
    #[test]
    fn the_shader_curves_like_the_formula() {
        let src = include_str!("lod_blend.wesl");
        let line = src
            .lines()
            .find(|l| l.starts_with("const CURVE_K"))
            .unwrap();
        let k: f64 = line
            .split('=')
            .nth(1)
            .unwrap()
            .trim()
            .trim_end_matches(';')
            .parse()
            .unwrap();
        for d in [10_000.0, 120_000.0, 400_000.0] {
            let want = ocw_world::lod::blend::curvature_drop(d);
            assert!((d * d * k - want).abs() < 1e-4 * want, "{d}");
        }
    }

    /// The materials' bands follow the reaches: the level-0 tiles morph and
    /// fade over the ring's last 15 %, a far square fades in over the finer
    /// level's band and out over its own; off: nothing.
    #[test]
    fn the_bands_follow_the_reaches() {
        let b = LodBlend {
            reach: Reach::new(Some(250_000.0), 2_000.0),
            ..Default::default()
        };
        assert_eq!(
            b.terrain_lod(false),
            Vec4::new(1_700.0, 2_000.0, -1.0, -1.0)
        );
        assert_eq!(
            b.terrain_lod(true),
            Vec4::new(1_700.0, 2_000.0, 1_700.0, 2_000.0)
        );
        let v = |kind, inner, outer| FarVariant {
            kind,
            inner,
            outer,
            ground: false,
        };
        let (lod, out) = b.far_lod(v(FarKind::L1, true, true));
        assert_eq!(lod, Vec4::new(25_500.0, 30_000.0, 1_700.0, 2_000.0));
        assert_eq!(out, Vec2::new(25_500.0, 30_000.0));
        let (lod, out) = b.far_lod(v(FarKind::L2, true, false));
        assert_eq!(lod, Vec4::new(102_000.0, 120_000.0, 25_500.0, 30_000.0));
        assert_eq!(out, Vec2::splat(-1.0));
        let (lod, _) = b.far_lod(v(FarKind::L3, true, false));
        assert_eq!(lod, Vec4::new(-1.0, -1.0, 102_000.0, 120_000.0));
        let (lod, _) = b.far_lod(v(FarKind::Package, true, false));
        assert_eq!(lod, Vec4::new(-1.0, -1.0, 1_700.0, 2_000.0));
        // The finer level is missing over loaded ground: only that
        // variant's material has the tiles.
        let covered = LodBlend {
            ground: GroundMask::new([[0.0, 0.0]], 1000.0, [500.0, 500.0]),
            ..b
        };
        let bare = FarVariant {
            ground: true,
            ..v(FarKind::L2, false, false)
        };
        for (v, size) in [(bare, 1000.0), (v(FarKind::L2, false, false), 0.0)] {
            let mut look = crate::far_terrain::FarLook::default();
            covered.set_look(&mut look, v);
            assert_eq!(look.ground.z, size);
            assert_eq!(look.ground_tiles != UVec4::ZERO, size > 0.0);
        }
        // Within 120 km: no L3, L2 does not morph.
        let near = LodBlend {
            reach: Reach::new(Some(60_000.0), 2_000.0),
            ..Default::default()
        };
        assert!(!near.l3_on());
        assert_eq!(near.far_lod(v(FarKind::L2, false, false)).0.x, -1.0);
        let off = LodBlend { off: true, ..b };
        assert_eq!(off.terrain_lod(true), Vec4::splat(-1.0));
        assert_eq!(off.far_lod(v(FarKind::L1, true, true)).0, Vec4::splat(-1.0));
        // The ring's boundary lies inside the loaded square.
        assert_eq!(level0_reach(2, 1000.0), 1_900.0);
        assert_eq!(level0_reach(6, 1000.0), 5_900.0);
    }
}
