//! The network glue both apps share (spec 6.2.1 N12): every drawn frame
//! into the client's network measure, the overlay's text (`net.overlay`,
//! `display.net_overlay`; drawn by `ocw_render::net_overlay`) and the
//! frame time a long frame dropped caught up by the prediction
//! (`ClientCore::catch_up`).
//!
//! Bevy's virtual clock advances at most `max_delta` (0.25 s) a frame:
//! after a frame of 2 s – a world or its tiles loading under the start
//! cover, a page that was in the background – the fixed prediction steps
//! are 1.75 s behind the server, which rode on. The app says with
//! [`ClockCatchUp`] whether its server runs on its own clock (remote, the
//! desktop's threaded local server: catch up) or on the same frames (the
//! browser's local server, frame capture: never).

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;

/// Whether the ride's server runs on its own clock, so dropped frame time
/// is caught up (set by the app).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClockCatchUp(pub bool);

/// The catch-up runs in this set (PreUpdate): before the app reads the
/// server's messages, so a state of the frame is never compared with
/// steps still to be caught up.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct CatchUpSet;

/// The overlay's text is renewed this often (s).
const OVERLAY_EVERY_S: f64 = 0.5;

pub struct NetPlugin;

impl Plugin for NetPlugin {
    fn build(&self, app: &mut App) {
        crate::configure_sets(app);
        app.init_resource::<ClockCatchUp>()
            .init_resource::<ocw_render::net_overlay::NetOverlay>()
            .add_systems(PreUpdate, catch_up_clock.in_set(CatchUpSet))
            .add_systems(
                Update,
                (net_frame, overlay_text)
                    .chain()
                    .in_set(crate::ViewExtrasSet),
            );
    }
}

/// The game time a frame dropped: the real frame time beyond what the
/// virtual clock advanced (0 when paused, with a manual time step, or
/// within a millisecond).
pub fn dropped_s(real_delta_s: f64, virtual_delta_s: f64, speed: f64, paused: bool) -> f64 {
    if paused || speed <= 0.0 {
        return 0.0;
    }
    let dropped = real_delta_s * speed - virtual_delta_s;
    if dropped > 0.001 { dropped } else { 0.0 }
}

fn catch_up_clock(world: &mut World) {
    if !world.get_resource::<ClockCatchUp>().is_some_and(|c| c.0) {
        return;
    }
    // A manual time step (frame capture, tests) is no frame clock.
    if world
        .get_resource::<TimeUpdateStrategy>()
        .is_some_and(|s| !matches!(s, TimeUpdateStrategy::Automatic))
    {
        return;
    }
    let (Some(real), Some(virt)) = (
        world.get_resource::<Time<Real>>(),
        world.get_resource::<Time<Virtual>>(),
    ) else {
        return;
    };
    let dropped = dropped_s(
        real.delta_secs_f64(),
        virt.delta_secs_f64(),
        virt.relative_speed_f64(),
        virt.is_paused(),
    );
    if dropped > 0.0
        && let Some(mut c) = crate::client_mut(world)
    {
        let steps = c.catch_up(dropped);
        if steps > 0 {
            debug!(
                steps,
                dropped_ms = dropped * 1000.0,
                "prediction caught up a long frame"
            );
        }
    }
}

/// The frame's riders as drawn into the client's network measure.
fn net_frame(world: &mut World) {
    let now = crate::now(world);
    if !world.contains_resource::<ocw_render::RideView>() {
        return;
    }
    world.resource_scope::<ocw_render::RideView, _>(|world, view| {
        if let Some(mut c) = crate::client_mut(world) {
            c.net_frame(now, &view.riders);
        }
    });
}

/// The overlay's text, twice a second while it shows.
fn overlay_text(world: &mut World, mut next: Local<f64>) {
    let now = crate::now(world);
    let show = world
        .get_resource::<ocw_render::net_overlay::NetOverlay>()
        .is_some_and(|o| o.show);
    if !show || now < *next {
        return;
    }
    *next = now + OVERLAY_EVERY_S;
    let Some(text) = crate::client(world).map(|c| c.net_overlay_text(now)) else {
        return;
    };
    let mut o = world.resource_mut::<ocw_render::net_overlay::NetOverlay>();
    if o.text != text {
        o.text = text;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_frame_drops_what_the_virtual_clock_did_not_advance() {
        // A 2 s frame, the virtual clock's 0.25 s.
        assert!((dropped_s(2.0, 0.25, 1.0, false) - 1.75).abs() < 1e-12);
        // An ordinary frame, a paused clock, a slowed one.
        assert_eq!(dropped_s(0.016, 0.016, 1.0, false), 0.0);
        assert_eq!(dropped_s(2.0, 0.0, 1.0, true), 0.0);
        assert!((dropped_s(1.0, 0.125, 0.5, false) - 0.375).abs() < 1e-12);
    }
}
