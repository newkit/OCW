//! The start room (spec 3.2.8): where the rider is – in the room, or in a
//! ride. One state ([`Whereabouts`]) for both apps, changed in two places
//! only: the app's start ([`start_in_room`], before its plugins) and the
//! start of a ride session ([`enter_ride`]).
//!
//! In the room there is **no ride**: no client, no server link, no world,
//! no recording and no ride sound. [`ocw_render::RideView`] stays (every
//! render system reads it) with a placeholder route, no riders and
//! [`ocw_render::RideView::no_ride`], so nothing of a ride is drawn. The
//! room itself is the workshop's scene: [`keep_open`] opens it and keeps
//! it open until a ride starts; its ‹ Back, *Go Ride!* and the small ride
//! window are off (there is nothing behind it).
//!
//! Ride systems run `.run_if(in_ride)`; console commands that need the
//! ride answer [`NOT_RIDING`].

use bevy::prelude::*;
use ocw_render::RideView;
use ocw_world::Route;

use crate::workshop::WorkshopState;

/// Where the rider is. Without the resource (the browser apps until stage
/// 12, headless tests): in a ride, as ever.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Whereabouts {
    /// In the start room: no ride.
    Room,
    /// In a ride.
    #[default]
    Ride,
}

/// What a command that needs a ride answers in the room.
pub const NOT_RIDING: &str = "not riding";

/// Run condition of the ride's systems: false in the start room.
pub fn in_ride(at: Option<Res<Whereabouts>>) -> bool {
    at.is_none_or(|w| *w == Whereabouts::Ride)
}

/// Whether the rider is in the start room.
pub fn in_room(world: &World) -> bool {
    world.get_resource::<Whereabouts>() == Some(&Whereabouts::Room)
}

/// The view of the room: a placeholder route, nobody on it, nothing of it
/// drawn.
pub fn room_view() -> RideView {
    RideView {
        no_ride: true,
        ..RideView::new(Route::test_loop())
    }
}

/// The app starts in the room (before its plugins are added, instead of
/// setting a ride up).
pub fn start_in_room(world: &mut World) {
    info!("start room: no ride, no world, no local server");
    world.insert_resource(Whereabouts::Room);
    world.insert_resource(room_view());
}

/// A ride session starts: out of the room, if the rider is in it (`true`).
/// The room closes – the bike on its stand is the one ridden – and the view
/// may draw a ride again. The app calls it before it reads the rider for
/// the session's hello.
pub fn enter_ride(world: &mut World) -> bool {
    if !in_room(world) {
        return false;
    }
    info!("start room: left for a ride");
    world.insert_resource(Whereabouts::Ride);
    if let Some(mut v) = world.get_resource_mut::<RideView>() {
        v.no_ride = false;
    }
    crate::workshop::close_for_ride(world);
    true
}

/// Opens the room's scene, keeps it open and up to date with the rider
/// while the rider is in the room (the head of the workshop's systems).
pub(crate) fn keep_open(world: &mut World, mut seen: Local<Option<crate::workshop::RoomSeen>>) {
    if !in_room(world) {
        *seen = None;
        return;
    }
    let Some(mut s) = world.get_resource_mut::<WorkshopState>() else {
        return;
    };
    if !s.page_back {
        s.page_back = true;
    }
    crate::workshop::follow_room(world, &mut seen);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Resource, Default)]
    struct Ran(u32);

    fn app() -> App {
        let mut app = App::new();
        app.init_resource::<Ran>()
            .add_systems(Update, (|mut r: ResMut<Ran>| r.0 += 1).run_if(in_ride));
        app
    }

    #[test]
    fn ride_systems_wait_in_the_room_and_run_without_the_state() {
        let mut app = app();
        app.update();
        assert_eq!(app.world().resource::<Ran>().0, 1, "no state: a ride");
        assert!(!enter_ride(app.world_mut()), "not in the room");
        start_in_room(app.world_mut());
        assert!(in_room(app.world()));
        assert!(app.world().resource::<RideView>().no_ride);
        app.update();
        assert_eq!(app.world().resource::<Ran>().0, 1);
        assert!(enter_ride(app.world_mut()));
        assert!(!app.world().resource::<RideView>().no_ride);
        app.update();
        assert_eq!(app.world().resource::<Ran>().0, 2);
        assert!(!enter_ride(app.world_mut()), "once");
    }
}
