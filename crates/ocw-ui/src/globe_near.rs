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
use ocw_worldstore::farview::{FarViewPlan, base_of};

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
    fn clear(&mut self, commands: &mut Commands) {
        for (_, e) in self.tiles.drain() {
            commands.entity(e).try_despawn();
        }
        self.plan = None;
        self.in_flight = 0;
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
) {
    let cam = view.globe.camera;
    let Some(loader) = loader.filter(|_| view.shown && cam.altitude_km < NEAR_KM) else {
        if !near.tiles.is_empty() || near.plan.is_some() {
            near.clear(&mut commands);
        }
        return;
    };
    let Some(index) = loader.index() else {
        return;
    };
    let with_l1 = cam.altitude_km < L1_KM;
    if near.plan.is_none() || near.with_l1 != with_l1 {
        let (l1, l2) = ranges_m(cam.altitude_km.min(NEAR_KM));
        near.plan = Some(FarViewPlan::with_ranges(
            index.clone(),
            base_of(&loader.index_url),
            l1,
            l2,
        ));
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
        let tile = match r
            .map_err(|e| (e, true))
            .and_then(|b| plan.arrived(name, &b).map_err(|e| (e, false)))
        {
            Ok(t) => t,
            Err((e, network)) => {
                if network {
                    plan.fetch_failed(name);
                }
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
    let step = plan.update(cam.lat, cam.lon, free);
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

    #[test]
    fn the_near_view_takes_in_more_ground_from_higher_up() {
        let (l1, l2) = ranges_m(300.0);
        assert_eq!(l1, 0.0);
        assert!((l2 - 250_000.0).abs() < 1.0);
        let (l1, l2) = ranges_m(20.0);
        assert!(l1 >= 15_000.0 && l2 >= 30_000.0);
        assert!(ranges_m(12.0).0 > 0.0);
    }
}
