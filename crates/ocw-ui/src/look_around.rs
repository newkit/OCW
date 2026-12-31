//! *Look around with the phone* in the app (spec 3.2.9): the glue
//! between the device's orientation ([`OrientationSource`]), the maths
//! ([`ocw_client::look_around`]), the finger ([`LookDrag`]) and the camera
//! ([`RideView::look_around`]). The view stands at the place of the
//! location mode ([`crate::here`]) and ends with it. An app without a
//! source has no control; the browser app gives one
//! (`apps/web/src/look_around.rs`). Off, only check for a tap or a change
//! to the location mode.
//!
//! The direction goes into this frame's camera and nowhere else: it is not
//! logged, sent or saved.

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use ocw_client::here::Light;
use ocw_client::look_around::view::{Event, View};
use ocw_client::look_around::{Bearings, declination_deg};
use ocw_render::RideView;
use ocw_render::camera::{CameraObstacles, FollowCamera};
use ocw_render::look_around::{LookView, Standing, fov_deg};

use crate::here::HereIcon;

/// The device's orientation. It is read only between the rider's tap on the
/// control and its end.
pub trait OrientationSource: Send + Sync + 'static {
    fn poll(&mut self) -> Vec<Event>;
    /// Let the sensors go.
    fn stop(&mut self);
    /// The control changed ([`View::json`]).
    fn show(&mut self, json: &str);
}

/// One finger on the picture while the view is on (window px since the
/// last frame); written by `crate::touch`.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct LookDrag {
    /// The view is on: a finger turns it and does not steer.
    pub on: bool,
    pub moved: Vec2,
    pub finger: Option<(u64, Vec2)>,
}

/// The control's state and its source.
#[derive(Resource)]
pub struct LookIcon {
    pub view: View,
    source: Box<dyn OrientationSource>,
    standing: Standing,
    /// The grid direction the game's camera had at the tap (°).
    start_deg: Option<f64>,
    /// The declination, and the place it is for.
    declination: Option<((f64, f64), f64)>,
    shown: String,
}

impl LookIcon {
    pub fn new(view: View, source: Box<dyn OrientationSource>) -> Self {
        Self {
            view,
            source,
            standing: Standing::default(),
            start_deg: None,
            declination: None,
            shown: String::new(),
        }
    }
}

pub struct LookAroundPlugin;

impl Plugin for LookAroundPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LookDrag>().add_systems(
            Update,
            step.in_set(crate::ViewExtrasSet)
                .after(crate::here::HereSet)
                .run_if(resource_exists::<LookIcon>)
                .run_if(resource_exists::<HereIcon>),
        );
    }
}

/// The year now, with its fraction.
fn year() -> f64 {
    let s = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    1970.0 + s / (365.2425 * 86_400.0)
}

/// The place to stand at: only in a ride of one's own two wheels (no
/// flight, no headset) and while the marker shows.
fn place(world: &World) -> Option<([f64; 2], (f64, f64))> {
    let icon = world.resource::<HereIcon>();
    if icon.here.light() != Light::On {
        return None;
    }
    let fix = icon.here.marker()?;
    let view = world.get_resource::<RideView>()?;
    let vr = world
        .get_resource::<ocw_render::vr::VrSession>()
        .is_some_and(|v| v.shown);
    if view.flight.is_some() || view.guided_camera.is_some() || view.local().is_none() || vr {
        return None;
    }
    Some((view.here?.at, (fix.lat, fix.lon)))
}

/// Where the ride's camera looks (° clockwise from the grid's north).
fn camera_deg(world: &mut World) -> f64 {
    let mut q = world.query_filtered::<&Transform, With<FollowCamera>>();
    q.iter(world).next().map_or(0.0, |t| {
        let f = t.forward();
        f64::from(f.x).atan2(f64::from(-f.z)).to_degrees()
    })
}

fn window_size(world: &mut World) -> Vec2 {
    let mut q = world.query_filtered::<&Window, With<PrimaryWindow>>();
    q.iter(world).next().map_or(Vec2::new(390.0, 844.0), |w| {
        Vec2::new(w.width().max(1.0), w.height().max(1.0))
    })
}

fn step(world: &mut World) {
    let at = place(world);
    let mut button = world.resource_mut::<LookIcon>();
    let events = button.source.poll();
    if events.is_empty()
        && !button.view.is_on()
        && button.view.offered() == at.is_some()
        && !button.shown.is_empty()
    {
        return;
    }
    let Some(mut icon) = world.remove_resource::<LookIcon>() else {
        return;
    };
    let i = &mut icon;
    for e in events {
        if matches!(e, Event::Started) {
            i.start_deg = None;
            i.standing = Standing::default();
        }
        i.view.event(e);
    }
    if i.view.offer(at.is_some()) {
        i.source.stop();
    }
    let drag = std::mem::take(&mut world.resource_mut::<LookDrag>().moved);
    let camera = at.filter(|_| i.view.is_on()).and_then(|(p, geo)| {
        let dt = world.resource::<Time>().delta_secs_f64();
        if drag != Vec2::ZERO {
            let size = window_size(world);
            let fov = fov_deg(f64::from(size.x / size.y));
            let d = (drag / size).as_dvec2();
            i.view.drag(d.x, d.y, fov);
        }
        let start_deg = *i.start_deg.get_or_insert_with(|| camera_deg(world));
        // (It changes by a degree in a hundred kilometres.)
        let near = |a: (f64, f64)| (a.0 - geo.0).abs() < 0.02 && (a.1 - geo.1).abs() < 0.02;
        let declination = match i.declination {
            Some((a, d)) if near(a) => d,
            _ => {
                let d = declination_deg(geo.0, geo.1, year());
                i.declination = Some((geo, d));
                d
            }
        };
        let look = i.view.step(
            dt,
            &Bearings {
                declination_deg: declination,
                grid_north_deg: world.resource::<RideView>().grid_north_deg,
                start_deg,
            },
        )?;
        // The ground there not loaded yet: the ride's camera stays.
        let eye = i.standing.step(
            world.get_resource::<ocw_render::Ground>()?,
            world.get_resource::<CameraObstacles>(),
            p,
            dt,
        )?;
        Some(LookView {
            eye,
            look: look.look,
            up: look.up,
        })
    });
    if !i.view.is_on() && i.declination.is_some() {
        // Nothing of the place is kept.
        i.declination = None;
        i.start_deg = None;
        i.standing = Standing::default();
    }
    let on = i.view.is_on();
    let waiting = on && camera.is_none();
    if world.resource::<LookDrag>().on != on {
        *world.resource_mut::<LookDrag>() = LookDrag {
            on,
            ..Default::default()
        };
    }
    if let Some(mut view) = world.get_resource_mut::<RideView>()
        && (view.look_around != camera || view.look_waiting != waiting)
    {
        view.look_around = camera;
        view.look_waiting = waiting;
    }
    let json = i.view.json();
    if json != i.shown {
        i.source.show(&json);
        i.shown = json;
    }
    world.insert_resource(icon);
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use ocw_client::here::{self, Here, RideNow};
    use ocw_client::look_around::Reading;
    use ocw_render::here::HereView;
    use ocw_world::Route;

    use super::*;

    #[derive(Default)]
    struct Said {
        events: Vec<Event>,
        stops: u32,
        shown: String,
    }

    /// The device, held by the test.
    struct Hand(Arc<Mutex<Said>>);

    impl OrientationSource for Hand {
        fn poll(&mut self) -> Vec<Event> {
            std::mem::take(&mut self.0.lock().unwrap().events)
        }
        fn stop(&mut self) {
            self.0.lock().unwrap().stops += 1;
        }
        fn show(&mut self, json: &str) {
            self.0.lock().unwrap().shown = json.into();
        }
    }

    struct NoPlace;

    impl crate::here::LocationSource for NoPlace {
        fn poll(&mut self) -> Vec<here::Event> {
            Vec::new()
        }
        fn stop(&mut self) {}
        fn show(&mut self, _: &str) {}
    }

    /// The location mode, on at a public square.
    fn located() -> Here {
        let mut h = Here::default();
        h.event(here::Event::Started, 0.0);
        let fix = here::Fix::read(47.139, 9.522, 5.0).unwrap();
        h.event(here::Event::Fix(fix), 0.1);
        h.tick(0.2, 0.1);
        let there = here::Found::Loaded {
            rider_m: 5.0,
            road_m: 5.0,
        };
        h.found(there, &RideNow::default(), 0.3);
        assert_eq!(h.light(), Light::On);
        h
    }

    fn app(hand: &Arc<Mutex<Said>>) -> App {
        let mut view = RideView::new(Route::test_loop());
        view.riders.push(ocw_render::RiderView {
            id: ocw_core::RiderId(1),
            name: "Ada Rider".into(),
            state: Default::default(),
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        view.here = Some(HereView {
            at: [30.0, 40.0],
            accuracy_m: 5.0,
        });
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, LookAroundPlugin))
            .insert_resource(view)
            .insert_resource(ocw_render::Ground(Arc::new(|_, _| Some(450.0))))
            .insert_resource(HereIcon::new(located(), Box::new(NoPlace)))
            .insert_resource(LookIcon::new(View::default(), Box::new(Hand(hand.clone()))));
        app.update();
        app
    }

    fn look(app: &App) -> Option<LookView> {
        app.world().resource::<RideView>().look_around
    }

    #[test]
    fn the_phone_streams_its_ground_before_moving_the_camera() {
        let hand = Arc::new(Mutex::new(Said::default()));
        let mut app = app(&hand);
        let ground = app
            .world_mut()
            .remove_resource::<ocw_render::Ground>()
            .unwrap();
        hand.lock().unwrap().events = vec![Event::Started];
        app.update();
        let view = app.world().resource::<RideView>();
        assert!(view.look_around.is_none() && view.look_waiting);
        let focus = ocw_render::flight_world::stream_focus(view).unwrap();
        assert_eq!(focus.centre, [30.0, 40.0]);
        assert!(focus.ahead.is_none());
        app.insert_resource(ground);
        app.update();
        assert!(!app.world().resource::<RideView>().look_waiting);
        assert_eq!(look(&app).unwrap().eye, [30.0, 451.6, 40.0]);
    }

    #[test]
    fn a_tap_puts_the_camera_there_and_the_end_of_the_location_gives_it_back() {
        let hand = Arc::new(Mutex::new(Said::default()));
        let mut app = app(&hand);
        assert!(look(&app).is_none(), "only offered");
        assert!(hand.lock().unwrap().shown.contains("\"offered\":true"));
        // Upright, to the east.
        let east = Reading {
            alpha: 270.0,
            beta: 90.0,
            gamma: 0.0,
            absolute: true,
            compass: None,
        };
        hand.lock().unwrap().events = vec![Event::Started, Event::Reading(east, 0.0)];
        app.update();
        let l = look(&app).expect("the view is on");
        assert_eq!(l.eye, [30.0, 451.6, 40.0]);
        // True east, some degrees beyond the compass's.
        let az = l.look[0].atan2(-l.look[2]).to_degrees();
        assert!((92.0..95.0).contains(&az), "{az}");
        assert!(app.world().resource::<LookDrag>().on);
        // A finger's drag to the left turns it to the right.
        app.world_mut().resource_mut::<LookDrag>().moved = Vec2::new(-100.0, 0.0);
        app.update();
        let l = look(&app).unwrap();
        assert!(l.look[0].atan2(-l.look[2]).to_degrees() > az + 5.0);
        // The location goes off.
        app.world_mut()
            .resource_mut::<HereIcon>()
            .here
            .event(here::Event::Stopped, 1.0);
        app.update();
        assert!(look(&app).is_none());
        assert!(!app.world().resource::<LookDrag>().on);
        let said = hand.lock().unwrap();
        assert_eq!(said.stops, 1, "the sensors are let go");
        assert!(said.shown.contains("\"offered\":false"));
    }
}
