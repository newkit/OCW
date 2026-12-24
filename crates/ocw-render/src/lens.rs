//! The lenses of the riders' glasses while they ride (spec 14 Phase 4,
//! 4C): the self-tinting lens follows the light where its rider is – clear
//! at night, in a tunnel and under heavy cloud, dark in full sun, changing
//! over seconds (`ocw_core::glasses`: the rule, pure) – and every lens
//! mirrors the open sky or, in a tunnel, its dark walls (`gear.wesl`,
//! KIND_LENS). The look is a material per small step of either, shared by
//! all riders; nothing is computed for riders without glasses.

use std::collections::HashMap;

use bevy::prelude::*;
use ocw_core::RiderId;
use ocw_core::glasses::{self, SELF_TINTING_MODEL};

use crate::RideView;
use crate::gear::{self, GearMaterial, LensTint, SKY_STEPS, TINT_STEPS};
use crate::riders::{Avatar, AvatarColours};

/// Whether the kit `variants` have the self-tinting lens.
pub fn worn(variants: &[String]) -> bool {
    variants.iter().any(|v| v == SELF_TINTING_MODEL)
}

/// A lens of an avatar's glasses: what its material is made from.
#[derive(Component, Debug, Clone)]
pub struct GlassesLens {
    /// The avatar's root ([`LensColours`]).
    pub avatar: Entity,
    pub slot: String,
    pub node: String,
    pub model_color: [f32; 4],
}

/// The colours an avatar (or the workshop's rider) was made in, on its
/// root.
#[derive(Component, Debug, Clone, Copy)]
pub struct LensColours(pub AvatarColours);

/// The materials of the lenses by their surface ([`gear::GearSurface::key`]):
/// those in use, let go when riders come or go and now and then.
#[derive(Default)]
pub(crate) struct LensMaterials(HashMap<Vec<u32>, Handle<GearMaterial>>);

impl LensMaterials {
    /// `material` is `lens` in `colours` already (as its avatar was made):
    /// no second one like it.
    fn know(
        &mut self,
        lens: &GlassesLens,
        colours: &AvatarColours,
        material: &Handle<GearMaterial>,
    ) {
        let s = gear::surface(&lens.slot, &lens.node, lens.model_color, colours);
        self.0
            .entry(s.key(false))
            .or_insert_with(|| material.clone());
    }

    /// The material of `lens` in `colours`.
    pub(crate) fn get(
        &mut self,
        assets: &mut Assets<GearMaterial>,
        lens: &GlassesLens,
        colours: &AvatarColours,
    ) -> Handle<GearMaterial> {
        let s = gear::surface(&lens.slot, &lens.node, lens.model_color, colours);
        self.0
            .entry(s.key(false))
            .or_insert_with(|| assets.add(s.material(false)))
            .clone()
    }
}

/// The tint the light where each rider is asks for: (rider, tint, share of
/// the open sky). Without a sky (a route without a clock) it is noon.
fn light_at_riders(
    view: &RideView,
    tunnels: Option<&crate::tunnel::Tunnels>,
) -> Vec<(RiderId, f32, f32)> {
    let sun = view
        .sky
        .as_ref()
        .map_or(45.0, |s| s.sky.sun.elevation_deg as f32);
    let cloud = view
        .weather
        .as_ref()
        .map_or(0.0, |w| ocw_weather::light::cloud_light(&w.state).stops);
    crate::sky::daylight_at_riders(view, tunnels)
        .map(|(id, day)| (id, glasses::tint_target(sun, cloud, day), day))
        .collect()
}

/// Per frame: each rider's self-tinting lens a little nearer to what the
/// light asks for (at once for a rider just seen), and the materials of
/// the lenses whose step changed.
#[allow(clippy::too_many_arguments)] // a Bevy system
pub(crate) fn tint_lenses(
    view: Res<RideView>,
    time: Res<Time>,
    tunnels: Option<Res<crate::tunnel::Tunnels>>,
    avatars: Query<(&Avatar, &LensColours)>,
    mut lenses: Query<(Entity, &GlassesLens, &mut MeshMaterial3d<GearMaterial>)>,
    mut assets: ResMut<Assets<GearMaterial>>,
    mut tints: Local<HashMap<RiderId, f32>>,
    mut materials: Local<LensMaterials>,
    mut shown: Local<HashMap<Entity, (u8, u8)>>,
    mut last: Local<(usize, u32)>,
) {
    let light = light_at_riders(&view, tunnels.as_deref());
    tints.retain(|id, _| light.iter().any(|l| l.0 == *id));
    for (id, target, _) in &light {
        let t = tints.entry(*id).or_insert(*target);
        *t = glasses::tint_after(*t, *target, time.delta_secs());
    }
    let mut seen = 0usize;
    for (entity, lens, mut material) in &mut lenses {
        let Ok((avatar, colours)) = avatars.get(lens.avatar) else {
            continue;
        };
        seen += 1;
        let mut c = colours.0;
        c.open_sky = light.iter().find(|l| l.0 == avatar.id).map_or(1.0, |l| l.2);
        let mut step = 0;
        if c.self_tint.is_some() {
            let t = tints.get(&avatar.id).copied().unwrap_or(1.0);
            c.self_tint = Some(LensTint::Level(t));
            step = (t * TINT_STEPS).round() as u8;
        }
        let now = (step, (c.open_sky * SKY_STEPS).round() as u8);
        match shown.insert(entity, now) {
            Some(before) if before == now => continue,
            Some(_) => {}
            None => materials.know(lens, &colours.0, &material.0),
        }
        let h = materials.get(&mut assets, lens, &c);
        if material.0 != h {
            material.0 = h;
        }
    }
    // Riders came or went, or a while passed: let go what no lens shows.
    last.1 += 1;
    if last.0 != seen || last.1 >= LET_GO_EVERY {
        *last = (seen, 0);
        shown.retain(|e, _| lenses.contains(*e));
        let used: std::collections::HashSet<_> = lenses.iter().map(|(_, _, m)| m.0.id()).collect();
        materials.0.retain(|_, h| used.contains(&h.id()));
    }
}

/// How often (frames) the materials of past steps are let go.
const LET_GO_EVERY: u32 = 600;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gear::GearKind;
    use ocw_core::ProfileId;
    use ocw_world::Route;

    fn rider(id: u32, distance: f64, parts: &[&str]) -> crate::RiderView {
        let mut r = crate::riders::tests::rider(id, ProfileId::Road, id == 1);
        r.state.distance = distance;
        r.parts = parts.iter().map(|p| p.to_string()).collect();
        r.look = Some(ocw_core::RiderLook {
            character: ocw_core::glasses::sent(Default::default(), parts),
            ..Default::default()
        });
        r
    }

    /// The lens of rider `id` as drawn: its cover and the sky it mirrors.
    fn lens(app: &mut App, id: u32) -> (f32, f32) {
        let w = app.world_mut();
        let mut q = w.query::<(&GlassesLens, &MeshMaterial3d<GearMaterial>)>();
        let found: Vec<_> = q
            .iter(w)
            .filter(|(l, _)| w.get::<Avatar>(l.avatar).unwrap().id == RiderId(id))
            .map(|(_, m)| m.0.clone())
            .collect();
        assert!(!found.is_empty(), "rider {id} wears glasses");
        let m = w.resource::<Assets<GearMaterial>>().get(&found[0]).unwrap();
        assert_eq!(m.extension.look.kind(), GearKind::Lens.code());
        (m.base.base_color.alpha(), m.extension.look.second.x)
    }

    /// Riding into a tunnel and out: the self-tinting lens of a rider in
    /// it clears over seconds, not at once, and darkens again; a rider
    /// outside keeps the dark lens, a fixed lens its colour – and in the
    /// tunnel no lens mirrors the sky.
    #[test]
    fn the_lens_clears_in_a_tunnel_and_darkens_outside() {
        let tinting = [glasses::SELF_TINTING_PART, "glasses.casual.mid"];
        let mut view = RideView::new(Route::test_loop());
        view.riders = vec![
            rider(1, 50.0, &tinting),
            rider(2, 60.0, &["glasses.budget.entry"]),
            rider(3, 900.0, &tinting),
        ];
        let mut app = crate::riders::tests::app(view);
        app.insert_resource(crate::tunnel::Tunnels::default());
        let secs = |app: &mut App, s: f32| {
            for _ in 0..(s / 0.02) as usize {
                app.update();
            }
        };
        app.update();
        app.update();
        let dark = lens(&mut app, 1);
        assert!(dark.0 > 0.85 && dark.1 == 1.0, "noon: {dark:?}");
        let fixed = lens(&mut app, 2).0;
        app.world_mut()
            .resource_mut::<crate::tunnel::Tunnels>()
            .stretches = vec![(0.0, 400.0)];
        secs(&mut app, 1.0);
        let soon = lens(&mut app, 1);
        assert!(soon.0 > 0.6, "not at once: {soon:?}");
        assert_eq!(soon.1, 0.0, "no sky in the tunnel");
        secs(&mut app, glasses::CLEAR_S);
        let clear = lens(&mut app, 1).0;
        assert!(clear < 0.25, "{clear}");
        assert_eq!(lens(&mut app, 2), (fixed, 0.0), "a fixed lens stays");
        assert_eq!(lens(&mut app, 3), dark, "outside");
        app.world_mut()
            .resource_mut::<crate::tunnel::Tunnels>()
            .stretches
            .clear();
        secs(&mut app, glasses::DARKEN_S);
        assert!(lens(&mut app, 1).0 > 0.75);
        // Few materials, however long the ride.
        let n = app.world().resource::<Assets<GearMaterial>>().len();
        assert!(n < 200, "{n}");
    }
}
