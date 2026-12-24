//! The sun's one shadow map on a wide screen (spec 4.5 *One map on a wide
//! screen*). Bevy fits a cascade around the whole view frustum. With one
//! cascade over 70 m (WebGL 2) that is 77 m of world in an upright phone's
//! 1024² map, but 139 m in the same phone held sideways: texels of 14 cm
//! and a receiver offset of half a metre ([`crate::world`]'s normal bias is
//! counted in texels), and the shadow of a rider faded away – the bicycle
//! seemed to hover.
//!
//! Where a texel would be larger than [`TEXEL_M`], the map leaves out the
//! far corners at the left and right edge of the view ([`fit_aspect`]). It
//! still reaches as far ahead, and never gets narrower than a square
//! window's (83 m): on a phone held sideways it holds the whole width of
//! the view up to 25 m ahead and the middle 60 % at the shadows' end. No
//! more memory, no more shadow casters. Maps that are fine enough (2048²
//! of a desktop, several cascades) stay Bevy's.

use bevy::camera::{CameraProjection, PerspectiveProjection, Projection};
use bevy::light::cascade::Cascade;
use bevy::light::{
    CascadeShadowConfig, Cascades, DirectionalLightShadowMap, SimulationLightSystems,
};
use bevy::math::Vec3A;
use bevy::prelude::*;

/// A texel of the sun's one map is no larger than this (m) as long as the
/// map can still cover a square window's view.
pub const TEXEL_M: f32 = 0.08;

pub struct ShadowFitPlugin;

impl Plugin for ShadowFitPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            fit_one_cascade
                .after(SimulationLightSystems::UpdateDirectionalLightCascades)
                .before(SimulationLightSystems::UpdateLightFrusta),
        );
    }
}

/// The aspect ratio the one map of `map_px` texels is fitted to for a view
/// of `aspect` with the vertical field of view `fov_y` (rad) and shadows as
/// far as `far` (m): the view's own while its texels are at most
/// [`TEXEL_M`], else narrower, down to a square window's.
pub fn fit_aspect(map_px: usize, fov_y: f32, aspect: f32, far: f32) -> f32 {
    let height = 2.0 * far * (fov_y * 0.5).tan();
    let widest = ((map_px as f32 * TEXEL_M / height).powi(2) - 1.0)
        .max(0.0)
        .sqrt();
    aspect.min(widest.max(1.0))
}

/// The cascade of `size` texels around the view frustum's `corners` (in the
/// view's space, `Projection::get_frustum_corners`), as Bevy fits one
/// (`bevy_light::cascade`, whose function is private): as wide as the
/// frustum's largest diagonal, so its size does not change while the view
/// turns, and moved in whole texels, so the shadows' edges stand still.
fn cascade_around(
    corners: [Vec3A; 8],
    size: f32,
    world_from_light: Mat4,
    light_from_view: Mat4,
) -> Cascade {
    let (mut min, mut max) = (Vec3A::splat(f32::MAX), Vec3A::splat(f32::MIN));
    for c in corners {
        let p = light_from_view.transform_point3a(c);
        min = min.min(p);
        max = max.max(p);
    }
    let diameter = corners[0]
        .distance(corners[6])
        .max(corners[4].distance(corners[6]))
        .ceil();
    let texel_size = diameter / size;
    let snap = |v: f32| (v / texel_size).floor() * texel_size;
    let near = Vec3A::new(
        snap(0.5 * (min.x + max.x)),
        snap(0.5 * (min.y + max.y)),
        max.z,
    );
    let light_from_world = world_from_light.transpose();
    let cascade_from_world = Mat4::from_cols(
        light_from_world.x_axis,
        light_from_world.y_axis,
        light_from_world.z_axis,
        (-near).extend(1.0),
    );
    let world_from_cascade = Mat4::from_cols(
        world_from_light.x_axis,
        world_from_light.y_axis,
        world_from_light.z_axis,
        world_from_light * near.extend(1.0),
    );
    // Orthographic, right-handed, reversed z.
    let clip_from_cascade = Mat4::from_cols(
        Vec4::new(2.0 / diameter, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 2.0 / diameter, 0.0, 0.0),
        Vec4::new(0.0, 0.0, (max.z - min.z).recip(), 0.0),
        Vec4::new(0.0, 0.0, 1.0, 1.0),
    );
    Cascade {
        world_from_cascade,
        clip_from_cascade,
        clip_from_world: clip_from_cascade * cascade_from_world,
        texel_size,
    }
}

/// Fits the sun's one cascade again where Bevy's is too coarse.
fn fit_one_cascade(
    map: Option<Res<DirectionalLightShadowMap>>,
    switches: Option<Res<crate::switches::RenderSwitches>>,
    views: Query<(&GlobalTransform, &Projection)>,
    mut lights: Query<
        (
            &GlobalTransform,
            &DirectionalLight,
            &CascadeShadowConfig,
            &mut Cascades,
        ),
        With<crate::sky::Sun>,
    >,
) {
    let Some(map) = map else { return };
    if switches.is_some_and(|s| s.shadow_fix.wide) {
        return;
    }
    for (at, light, config, mut cascades) in &mut lights {
        let ([far], true) = (&config.bounds[..], light.shadow_maps_enabled) else {
            continue;
        };
        let world_from_light = Mat4::from_quat(at.rotation());
        for (view, list) in &mut cascades.bypass_change_detection().cascades {
            let ([one], Ok((camera, Projection::Perspective(p)))) =
                (&mut list[..], views.get(*view))
            else {
                continue;
            };
            let aspect = fit_aspect(map.size, p.fov, p.aspect_ratio, *far);
            if aspect >= p.aspect_ratio {
                continue;
            }
            let narrow = PerspectiveProjection {
                aspect_ratio: aspect,
                ..p.clone()
            };
            *one = cascade_around(
                narrow.get_frustum_corners(-config.minimum_distance, -far),
                map.size as f32,
                world_from_light,
                world_from_light.transpose() * camera.to_matrix(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quality::{PHONE_SHADOW_MAP_PX, QualityLevel, QualityPreset};
    use bevy::light::cascade::build_directional_light_cascades;

    const FOV: f32 = crate::camera::DEFAULT_FOV;

    /// The sun's one cascade for a camera behind a rider, as the app's
    /// schedule leaves it: Bevy's fit, then ours (`wide`: only Bevy's).
    fn cascade(aspect: f32, map_px: usize, yaw: f32, sun: Vec3, wide: bool) -> (Cascade, Mat4) {
        let mut app = App::new();
        app.insert_resource(DirectionalLightShadowMap { size: map_px })
            .add_systems(
                PostUpdate,
                build_directional_light_cascades
                    .in_set(SimulationLightSystems::UpdateDirectionalLightCascades),
            )
            .add_plugins(ShadowFitPlugin);
        let mut switches = crate::switches::RenderSwitches::default();
        switches.shadow_fix.wide = wide;
        app.insert_resource(switches);
        let camera = Transform::from_rotation(Quat::from_rotation_y(yaw))
            * Transform::from_xyz(0.0, 2.2, 6.0).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y);
        let view = app
            .world_mut()
            .spawn((
                GlobalTransform::from(camera),
                Projection::Perspective(PerspectiveProjection {
                    fov: FOV,
                    aspect_ratio: aspect,
                    ..default()
                }),
                Camera::default(),
            ))
            .id();
        let light = app
            .world_mut()
            .spawn((
                crate::sky::Sun,
                DirectionalLight {
                    shadow_maps_enabled: true,
                    ..default()
                },
                QualityPreset::of(QualityLevel::Low).cascades(),
                Cascades::default(),
                GlobalTransform::from(Transform::IDENTITY.looking_to(-sun, Vec3::Y)),
            ))
            .id();
        app.update();
        let c = &app.world().get::<Cascades>(light).unwrap().cascades[&view];
        assert_eq!(c.len(), 1);
        (c[0].clone(), camera.to_matrix())
    }

    /// Low's one cascade reaches 70 m only on WebGL 2 builds and here.
    const FAR: f32 = 70.0;

    fn suns() -> [Vec3; 4] {
        [
            Vec3::new(0.3, 0.9, 0.2),
            Vec3::new(1.0, 0.5, 0.0),
            Vec3::new(0.0, 0.4, 1.0),
            Vec3::new(-0.6, 0.25, -0.7),
        ]
        .map(Vec3::normalize)
    }

    /// Regression (2026-12-23): on a phone held sideways the rider had no
    /// shadow on the road, the bicycle seemed to hover: the map's texels
    /// were 14 cm, upright 8 cm. Both ways round they are about 8 cm now.
    #[test]
    fn a_phone_held_sideways_has_the_shadow_texels_of_an_upright_one() {
        for (w, h) in [(360.0, 640.0), (390.0, 844.0), (430.0, 932.0)] {
            for sun in suns() {
                for yaw in [0.0, 0.7, 2.0] {
                    let px = PHONE_SHADOW_MAP_PX;
                    let texel = |aspect, wide| cascade(aspect, px, yaw, sun, wide).0.texel_size;
                    let (upright, sideways) = (texel(w / h, false), texel(h / w, false));
                    assert_eq!(upright, texel(w / h, true), "upright: Bevy's");
                    assert!(texel(h / w, true) > 0.11, "what it was");
                    assert!(sideways <= TEXEL_M * 1.03, "{w} x {h}: {sideways}");
                    assert!(sideways <= upright * 1.1, "{w} x {h}: {upright} {sideways}");
                }
            }
        }
    }

    /// What the narrower map leaves out: on a phone held sideways every
    /// point of the view up to 25 m ahead is still in it, over the whole
    /// width, and the middle part of the view up to the end of the shadows.
    #[test]
    fn only_the_far_corners_leave_the_map() {
        for sun in suns() {
            for yaw in [0.0, 0.7, 2.0] {
                let aspect = 844.0 / 390.0;
                let (c, world) = cascade(aspect, PHONE_SHADOW_MAP_PX, yaw, sun, false);
                let inside = |ahead: f32, side: f32| {
                    // On the ground, `side` of the view's half width.
                    let x = ahead * (FOV * 0.5).tan() * aspect * side;
                    let mut p = world.transform_point3(Vec3::new(x, 0.0, -ahead));
                    p.y = 0.0;
                    let n = c.clip_from_world.project_point3(p);
                    n.x.abs() <= 1.0 && n.y.abs() <= 1.0
                };
                // How far ahead (m), and how much of the view's width.
                let kept = [
                    (3.0, 1.0),
                    (10.0, 1.0),
                    (25.0, 1.0),
                    (40.0, 0.85),
                    (50.0, 0.75),
                    (60.0, 0.7),
                    (68.0, 0.6),
                ];
                for (ahead, width) in kept {
                    for side in [-1.0, -0.5, 0.0, 0.5, 1.0].map(|s| s * width) {
                        assert!(inside(ahead, side), "{sun} {yaw}: {ahead} m, {side}");
                    }
                }
            }
        }
    }

    /// Fine maps and narrow views keep the view's own shape; a very small
    /// map is never fitted narrower than a square window.
    #[test]
    fn a_fine_map_stays_as_it_is() {
        for aspect in [0.46, 1.0, 16.0 / 9.0, 2.17] {
            assert_eq!(fit_aspect(2048, FOV, aspect, FAR), aspect);
            assert_eq!(fit_aspect(512, FOV, aspect, FAR), aspect.min(1.0));
        }
        let sun = suns()[0];
        let (ours, bevy) = (
            cascade(16.0 / 9.0, 2048, 0.4, sun, false).0,
            cascade(16.0 / 9.0, 2048, 0.4, sun, true).0,
        );
        assert_eq!(ours.clip_from_world, bevy.clip_from_world);
        assert_eq!(ours.texel_size, bevy.texel_size);
    }

    /// Our copy of Bevy's fit is Bevy's: the same corners give the same map.
    #[test]
    fn the_copy_fits_as_bevy_does() {
        for sun in suns() {
            let (bevy, view) = cascade(1.7, 1024, 0.9, sun, true);
            let p = PerspectiveProjection {
                fov: FOV,
                aspect_ratio: 1.7,
                ..default()
            };
            let rotation = Transform::IDENTITY.looking_to(-sun, Vec3::Y).rotation;
            let world_from_light = Mat4::from_quat(rotation);
            let ours = cascade_around(
                p.get_frustum_corners(-0.1, -FAR),
                1024.0,
                world_from_light,
                world_from_light.transpose() * view,
            );
            assert_eq!(ours.texel_size, bevy.texel_size);
            assert!(
                ours.clip_from_world.abs_diff_eq(bevy.clip_from_world, 1e-3),
                "{sun}"
            );
        }
    }
}
