//! The globe's near 3D view (spec 4.7.4 R-3, from the pyramid of S-3b):
//! when the region picker's camera comes down below [`NEAR_KM`], the land
//! under it is drawn in 3D from the far view's L2 tiles (and its L1 tiles
//! below [`L1_KM`]) – the relief with the far terrain's colours on the
//! sphere, so the rider sees the mountains and valleys of the area before
//! keeping it. The tiles come from the world's `lod.json` (the app's
//! [`FarViewLoader`]) around the point the camera looks at; nothing of it
//! exists while the globe is far out or hidden.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use bevy::camera::visibility::RenderLayers;
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use ocw_client::globe::geo::EARTH_RADIUS_KM;
use ocw_render::far_view::globe_arrays;
use ocw_render::package::TileLook;
use ocw_world::geo::UtmZone;
use ocw_world::lod::{Level, LodName, LodTile};
use ocw_worldstore::farview::FarViewPlan;

use crate::far_view::{FarViewLoader, Inbox};
use crate::globe::{GLOBE_LAYER, GlobeView};

/// Below this camera altitude the near view is drawn (km).
pub const NEAR_KM: f64 = 400.0;
/// Below this, the L1 tiles too (km).
pub const L1_KM: f64 = 60.0;
/// The near view's lift above the sphere (km): over its lowest layer (the
/// built tiles), under the lines.
pub const LIFT_KM: f64 = 0.16;
/// Heights are drawn true to scale.
pub const EXAGGERATION: f64 = 1.0;
/// Files asked for at once.
const IN_FLIGHT: usize = 16;

/// The near view's tiles and their plan.
#[derive(Resource, Default)]
pub struct GlobeNear {
    plan: Option<FarViewPlan>,
    inbox: Inbox,
    in_flight: usize,
    tiles: HashMap<LodName, Entity>,
    material: Option<Handle<StandardMaterial>>,
    /// The camera's altitude band the plan was made for (L1 or not).
    with_l1: bool,
    /// The plan takes the index and ranges anew (the camera rose above
    /// [`NEAR_KM`] since).
    replan: bool,
    /// Shown tiles by level (`globe info`).
    pub shown: (usize, usize),
    /// The tiles' heights (lines without heights are laid on the relief
    /// by them, spec 3.2.1) and their zones.
    heights: HashMap<LodName, Arc<LodTile>>,
    zones: BTreeSet<UtmZone>,
    /// Bumped whenever a tile comes or goes.
    pub revision: u64,
}

impl GlobeNear {
    /// The globe closed: everything goes, and answers still on the way go
    /// nowhere.
    fn close(&mut self, commands: &mut Commands) {
        self.drop_tiles(commands);
        self.plan = None;
        self.inbox = Inbox::default();
        self.in_flight = 0;
    }

    /// The camera rose: the tiles go; the plan stays, so files that failed
    /// are not asked for afresh each time the camera comes down.
    fn drop_tiles(&mut self, commands: &mut Commands) {
        for (_, e) in self.tiles.drain() {
            commands.entity(e).try_despawn();
        }
        if let Some(p) = self.plan.as_mut() {
            p.forget_tiles();
        }
        self.replan = true;
        self.shown = (0, 0);
        self.heights.clear();
        self.revision += 1;
    }

    /// The relief's height (m) at (lat, lon) as the near view draws it:
    /// from its L1 tile when the L1 tiles are shown, else its L2 tile;
    /// `None` where no tile with data is here.
    pub fn height_at(&self, lat: f64, lon: f64) -> Option<f64> {
        let levels: &[Level] = if self.with_l1 {
            &[Level::L1, Level::L2]
        } else {
            &[Level::L2]
        };
        for &level in levels {
            for &zone in &self.zones {
                if (lon - zone.central_meridian()).abs() > 9.0 {
                    continue;
                }
                let (e, n) = zone.forward(lat, lon);
                let name = LodName::containing(level, zone, e, n);
                if let Some(h) = self.heights.get(&name).and_then(|t| t.height_at(e, n)) {
                    return Some(f64::from(h));
                }
            }
        }
        None
    }
}

/// The ranges around the camera's point (m) at an altitude (km): the
/// ground the view takes in, L1 only when close.
pub fn ranges_m(altitude_km: f64) -> (f64, f64) {
    let l2 = (altitude_km * 1.2 * 1000.0).clamp(30_000.0, 250_000.0);
    let l1 = if altitude_km < L1_KM {
        (altitude_km * 1000.0).clamp(15_000.0, 40_000.0)
    } else {
        0.0
    };
    (l1, l2)
}

/// Loads and draws the near view (see the module docs).
#[allow(clippy::too_many_arguments)] // a Bevy system
pub fn near_view(
    mut commands: Commands,
    view: Res<GlobeView>,
    loader: Option<Res<FarViewLoader>>,
    mut near: ResMut<GlobeNear>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut vis: Query<&mut Visibility>,
    time: Res<Time<Real>>,
) {
    let now_s = time.elapsed_secs_f64();
    let cam = view.globe.camera;
    let Some(loader) = loader.filter(|_| view.shown) else {
        if !near.tiles.is_empty() || near.plan.is_some() {
            near.close(&mut commands);
        }
        return;
    };
    if cam.altitude_km >= NEAR_KM {
        if !near.tiles.is_empty() {
            near.drop_tiles(&mut commands);
        }
        return;
    }
    let (Some(index), Some(base)) = (loader.index(), loader.base()) else {
        return;
    };
    let with_l1 = cam.altitude_km < L1_KM;
    if near.plan.is_none() || near.replan || near.with_l1 != with_l1 {
        let (l1, l2) = ranges_m(cam.altitude_km.min(NEAR_KM));
        match near.plan.as_mut().filter(|p| p.base == base) {
            // What is here, on the way or failed stays.
            Some(p) => {
                p.set_index(index.clone());
                p.set_radii([l1, l2, 0.0]);
            }
            None => {
                near.plan = Some(
                    FarViewPlan::with_ranges(index.clone(), base, l1, l2)
                        .with_max_tries(ocw_worldstore::retry::TRIES),
                );
            }
        }
        near.replan = false;
        near.with_l1 = with_l1;
        near.revision += 1;
    }
    // Answers in: a mesh per tile.
    let mat = near
        .material
        .get_or_insert_with(|| {
            materials.add(StandardMaterial {
                base_color: Color::WHITE,
                perceptual_roughness: 0.95,
                reflectance: 0.1,
                cull_mode: None,
                ..default()
            })
        })
        .clone();
    let layer = RenderLayers::layer(GLOBE_LAYER);
    let look = TileLook::default();
    for (key, r) in near.inbox.clone().take_all() {
        near.in_flight = near.in_flight.saturating_sub(1);
        let (Some(name), Some(plan)) = (LodName::parse(&key), near.plan.as_mut()) else {
            continue;
        };
        let got = match r {
            Ok(b) => plan.arrived(name, &b),
            Err(e) => {
                plan.fetch_failed(name, &e.why, e.missing, now_s);
                Err(e.why)
            }
        };
        let tile = match got {
            Ok(t) => t,
            Err(e) => {
                debug!("globe near view: {e}");
                continue;
            }
        };
        let arrays = globe_arrays(&tile, &look, EARTH_RADIUS_KM, LIFT_KM, EXAGGERATION);
        if arrays.indices.is_empty() {
            continue;
        }
        near.zones.insert(name.zone);
        near.heights.insert(name, Arc::new(tile));
        near.revision += 1;
        let e = commands
            .spawn((
                Mesh3d(meshes.add(arrays.mesh())),
                MeshMaterial3d(mat.clone()),
                Transform::default(),
                NotShadowCaster,
                Visibility::Hidden,
                layer.clone(),
                Name::new(format!("globe near {}", name.name())),
            ))
            .id();
        if let Some(old) = near.tiles.insert(name, e) {
            commands.entity(old).try_despawn();
        }
    }
    // The tiles around the camera's point.
    let free = IN_FLIGHT.saturating_sub(near.in_flight);
    let inbox = near.inbox.clone();
    let Some(plan) = near.plan.as_mut() else {
        return;
    };
    let step = plan.update(cam.lat, cam.lon, now_s, free);
    let mut asked = 0;
    for (name, url) in step.fetch {
        asked += 1;
        loader.fetch().request(name.name(), url, inbox.clone());
    }
    near.in_flight += asked;
    for n in step.evict {
        if let Some(e) = near.tiles.remove(&n) {
            commands.entity(e).try_despawn();
        }
        if near.heights.remove(&n).is_some() {
            near.revision += 1;
        }
    }
    // An L2 square is hidden where all four L1 … its L1 tile is drawn.
    let l1: std::collections::HashSet<LodName> = near
        .tiles
        .keys()
        .filter(|n| n.level == Level::L1)
        .copied()
        .collect();
    let mut shown = (0, 0);
    for (n, e) in &near.tiles {
        let show = match n.level {
            Level::L1 => with_l1,
            Level::L2 => {
                !with_l1
                    || !n
                        .sub_squares()
                        .iter()
                        .all(|((sx, sk), _)| l1.contains(&n.child(*sx, *sk)))
            }
            // The globe's near view takes L1 and L2 only.
            Level::L3 => false,
        };
        if show {
            if n.level == Level::L1 {
                shown.0 += 1;
            } else {
                shown.1 += 1;
            }
        }
        if let Ok(mut v) = vis.get_mut(*e) {
            let want = if show {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
            if *v != want {
                *v = want;
            }
        }
    }
    near.shown = shown;
}

/// Adds the near view to the globe (by [`crate::globe::GlobePlugin`]).
pub fn plugin(app: &mut App) {
    app.init_resource::<GlobeNear>()
        .add_systems(Update, near_view.run_if(resource_exists::<Assets<Mesh>>));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::far_view::tests::earth_site;
    use crate::far_view::{FetchFail, LodFetch};
    use bevy::time::TimeUpdateStrategy;
    use ocw_client::globe::GlobeCamera;
    use std::sync::Mutex;

    #[test]
    fn the_near_view_takes_in_more_ground_from_higher_up() {
        let (l1, l2) = ranges_m(300.0);
        assert_eq!(l1, 0.0);
        assert!((l2 - 250_000.0).abs() < 1.0);
        let (l1, l2) = ranges_m(20.0);
        assert!(l1 >= 15_000.0 && l2 >= 30_000.0);
        assert!(ranges_m(12.0).0 > 0.0);
    }

    /// A made-up earth served from memory that writes down each request
    /// and answers the tiles with `fail` where it is set.
    struct Site {
        files: HashMap<String, Vec<u8>>,
        fail: Option<u16>,
        asked: Asked,
        clock: Arc<Mutex<f64>>,
    }

    /// The object requests: when (s) and what.
    type Asked = Arc<Mutex<Vec<(f64, String)>>>;

    impl LodFetch for Site {
        fn request(&self, key: String, url: String, inbox: Inbox) {
            // A tile's key is its name; the lists' keys are not.
            let tile = LodName::parse(&key).is_some();
            if tile {
                let now = *self.clock.lock().unwrap();
                self.asked.lock().unwrap().push((now, url.clone()));
            }
            let r = match self.fail.filter(|_| tile) {
                Some(s) => Err(FetchFail::status(&url, s)),
                None => self
                    .files
                    .get(&url)
                    .cloned()
                    .ok_or_else(|| FetchFail::status(&url, 404)),
            };
            inbox.put(key, r);
        }
    }

    const FRAME_S: f64 = 0.5;

    struct Globe {
        app: App,
        asked: Asked,
        clock: Arc<Mutex<f64>>,
        place: (f64, f64),
    }

    /// The globe in an app over the earth's `file`, its lists read around
    /// the first region by the ride's loader.
    fn globe(file: &str, fail: Option<u16>) -> Globe {
        let site = earth_site();
        let file = file.replace("VERSION", &site.version);
        let asked = Asked::default();
        let clock = Arc::new(Mutex::new(0.0));
        let fetch = Site {
            files: site.files,
            fail,
            asked: asked.clone(),
            clock: clock.clone(),
        };
        let mut loader = FarViewLoader::new(format!("site/earth/{file}"), Box::new(fetch))
            .with_params(site.params);
        loader.set_reach(Some(60_000.0));
        let mut ride = ocw_render::far_view::FarView::default();
        while loader.index().is_none() {
            loader.step(Some(site.places[0]), 0.0, &mut ride);
        }
        asked.lock().unwrap().clear();
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_secs_f64(FRAME_S),
            ))
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<GlobeView>()
            .insert_resource(loader);
        plugin(&mut app);
        Globe {
            app,
            asked,
            clock,
            place: site.places[0],
        }
    }

    impl Globe {
        fn camera(&mut self, shown: bool, altitude_km: f64) {
            let (lat, lon) = self.place;
            let mut v = self.app.world_mut().resource_mut::<GlobeView>();
            v.shown = shown;
            v.globe.jump_to(GlobeCamera::new(lat, lon, altitude_km));
        }

        fn run(&mut self, seconds: f64) {
            for _ in 0..(seconds / FRAME_S) as usize {
                *self.clock.lock().unwrap() += FRAME_S;
                self.app.update();
            }
        }

        /// The times each file was asked for.
        fn times(&self) -> HashMap<String, Vec<f64>> {
            let mut m: HashMap<String, Vec<f64>> = HashMap::new();
            for (t, u) in self.asked.lock().unwrap().iter() {
                m.entry(u.clone()).or_default().push(*t);
            }
            m
        }
    }

    /// The near view asks for the tiles where the earth has them, whether
    /// the world was opened by the root or by a pinned `versions/` file
    /// (2026-12-24: `versions/objects/…`, all 404), and draws them.
    #[test]
    fn the_near_view_asks_for_the_earths_tiles_beside_its_versions() {
        for file in ["root.json", "versions/VERSION.json"] {
            let mut g = globe(file, None);
            g.camera(true, 20.0);
            g.run(30.0);
            let times = g.times();
            assert!(times.len() > 4, "{file}: {}", times.len());
            for (url, t) in &times {
                assert!(url.starts_with("site/earth/objects/"), "{file}: {url}");
                assert_eq!(t.len(), 1, "{file}: {url} asked for once");
            }
            let near = g.app.world().resource::<GlobeNear>();
            let (wanted, have, waiting, failed) = near.plan.as_ref().unwrap().counts();
            assert_eq!((have, waiting, failed), (wanted, 0, 0), "{file}");
            assert_eq!(have, times.len(), "{file}: all came");
        }
    }

    /// A tile that is not there is asked for once while the globe is open,
    /// also when the camera rises and comes down again.
    #[test]
    fn a_missing_tile_is_asked_for_once() {
        let mut g = globe("root.json", Some(404));
        for altitude_km in [20.0, 100.0, 1000.0, 20.0] {
            g.camera(true, altitude_km);
            g.run(60.0);
        }
        let times = g.times();
        assert!(times.len() > 4);
        assert!(times.values().all(|t| t.len() == 1), "{times:?}");
        // Opened again: once more.
        g.camera(false, 20.0);
        g.run(1.0);
        g.camera(true, 20.0);
        g.run(60.0);
        assert!(g.times().values().all(|t| t.len() <= 2));
        assert!(g.times().values().any(|t| t.len() == 2));
    }

    /// A tile the site fails to give is tried five times with growing
    /// pauses, then left out until the globe is opened again.
    #[test]
    fn a_failing_tile_is_tried_a_few_times_with_growing_pauses() {
        let mut g = globe("root.json", Some(503));
        g.camera(true, 20.0);
        g.run(300.0);
        let times = g.times();
        assert!(times.len() > 4);
        for (url, t) in &times {
            assert_eq!(
                t.len(),
                ocw_worldstore::retry::TRIES as usize,
                "{url}: {t:?}"
            );
            let pauses: Vec<f64> = t.windows(2).map(|w| w[1] - w[0]).collect();
            for (p, want) in pauses.iter().zip(ocw_worldstore::retry::BACKOFF_S) {
                assert!(*p >= want as f64, "{url}: {pauses:?}");
            }
            assert!(pauses.windows(2).all(|w| w[1] > w[0]), "{url}: {pauses:?}");
        }
    }
}
