//! The in-game menu (spec §3.2.1), Bevy-free and shared by the desktop and
//! browser apps (spec §14 Phase 10, B6: one menu, Q6 full parity):
//!
//! - [`model`]: pages, the page stack, focus, paging (six rows and Back,
//!   the ten-foot rule) and the [`model::Platform`] filter,
//! - [`controls`]: keys and gamepad buttons → menu actions (the apps read
//!   their input into [`controls::Pressed`]),
//! - [`pages`]: the Settings / Workshop / Workouts / World rows (each a
//!   console line), [`weather`] the weather machine, [`time`] the time
//!   machine, [`voice`] the voice pages, [`trust`] the trust dialog and
//!   the trusted keys (spec §4.7 *User keys*), [`devices`] Settings →
//!   Devices (one page by role: Trainer, Heart rate, Steering, ANT+,
//!   Search for devices; connect, forget), [`heart_rate`] Devices →
//!   Heart rate (discover, pair, forget), [`steering`] Devices →
//!   Steering, [`room`] the start room's list and the way between it and
//!   a ride (spec 3.2.8),
//! - [`hint`]: the text under a page; [`status_line`] the ride status
//!   strip (the workshop's).
//!
//! The Bevy glue (input → model → `ocw_render::menu::MenuView`) is
//! `ocw_ui::menu`, the same for both apps.

pub mod calendar;
pub mod controls;
pub mod devices;
pub mod files;
// The preview of an imported GPX (spec 2.7, stages 2 and 3).
pub mod gpx_preview;
pub mod heart_rate;
pub mod history;
// In-place letter selection in the text fields (spec 3.2.1 *Text fields*).
pub mod inplace;
pub mod join;
pub mod model;
pub mod navi;
pub mod pages;
// World → Where to ride (spec 4.7.5 E6).
pub mod offline_area;
pub mod open_rooms;
pub mod places;
pub mod planned;
pub mod planned_file;
pub mod planned_time;
// World → Regions (spec 4.7.4 R-2).
pub mod regions;
// The way between the start room and a ride (spec 3.2.8).
pub mod room;
pub mod rooms;
pub mod routes;
pub mod sharing;
pub mod steering;
pub mod streamed;
pub mod time;
pub mod traffic;
pub mod trust;
pub mod voice;
pub mod weather;
pub mod where_to_ride;

use ocw_core::mps_to_kmh;
use ocw_render::RideView;

use model::Page;

/// The ride status strip (power, speed, trainer and steering), shown in
/// the workshop; the menu's top page has none (user, 2026-11-29).
pub fn status_line(view: &RideView, units: ocw_render::hud::Units) -> String {
    match view.local() {
        Some(r) => {
            let (speed, unit) = units.speed(mps_to_kmh(r.state.speed));
            format!("{:.0} W   {speed:.1} {unit}   {}", r.power_w, view.status)
        }
        None => view.status.clone(),
    }
}

/// The control hint at the bottom of `page` (`list_pages` pages of a
/// list, `depth` pages open).
pub fn hint(page: Page, list_pages: usize, depth: usize) -> String {
    let back = if depth > 1 { "back" } else { "close" };
    match page {
        // The loading strip has one button, and Esc is the same (3.2.8).
        Page::LoadingRide => return "Enter/A or Esc/B cancel".into(),
        Page::NotStarted => return "Enter/A or Esc/B close".into(),
        Page::RideEnded => return "Up/Down move   Enter/A select   Esc/B ride on".into(),
        // One line under the room's narrow list.
        Page::Room => return "Enter/A open   Esc/B more, quit".into(),
        Page::RoomMore => return "Enter/A select   Esc/B back".into(),
        // One line under the same narrow panel.
        Page::Sub(
            pages::Page::OpenRooms
            | pages::Page::PlacesMore
            | pages::Page::PlaceRoutes
            | pages::Page::PlannedRides
            | pages::Page::PlannedDays
            | pages::Page::PlannedDay(_),
        ) if list_pages > 1 => {
            return "←/→ page   Esc/B back".into();
        }
        Page::Sub(
            pages::Page::OpenRooms
            | pages::Page::PlannedRides
            | pages::Page::PlannedDays
            | pages::Page::PlannedDay(_),
        ) => return "Enter/A open   Esc/B back".into(),
        Page::Sub(pages::Page::PlacesMore | pages::Page::PlaceCard | pages::Page::PlaceRoutes) => {
            return "Enter/A select   Esc/B back".into();
        }
        Page::Sub(pages::Page::OpenRoom(_) | pages::Page::PlannedRide(_)) => {
            return "Enter/A select   Esc/B back".into();
        }
        Page::WaitTrainer => return "Enter/A select   Esc/B back to the room".into(),
        // The calendar (spec §14 Phase 9, S9a): day, week, month.
        Page::Sub(pages::Page::Calendar(_)) => {
            return format!("←→ day  ↑↓ week  PgUp/PgDn, LB/RB month  Enter/A set  Esc/B {back}");
        }
        // The preset grid (spec §14 Phase 9, S5): the arrows move.
        Page::Sub(p) if p.grid_columns().is_some() => {
            return format!("Arrows move   Enter/A choose   Esc/B {back}");
        }
        // A binding row: Enter waits for the new key (spec §3.2.1 M9).
        Page::Sub(pages::Page::BindGroup(_)) => {
            return format!("Enter/A new key or button   Left/Right step   Esc/B {back}");
        }
        Page::Sub(p) if p.is_history_page() => {
            return format!(
                "Up/Down move   {}Enter/A select   Esc/B {back}",
                if list_pages > 1 {
                    "Left/Right page   "
                } else {
                    ""
                }
            );
        }
        // World → Regions (spec 4.7.4 R-2): one line, the page is full;
        // Tab / Y give the globe beside it the keys (R-3).
        Page::Sub(
            p @ (pages::Page::Regions | pages::Page::RegionLevel(_) | pages::Page::RegionReady),
        ) if regions::is_regions_page(p) => {
            return format!("↑↓ ←→ move  Enter/A select  Tab/Y globe  Esc/B {back}");
        }
        Page::Sub(p) if regions::is_regions_page(p) => {
            return format!("↑/↓ move   ←/→ change   Enter/A select   Esc/B {back}");
        }
        // World → Change world: Tab / Y give the globe beside it the keys
        // to pick a start point (spec 3.2.1 *Start point on the globe*).
        Page::Sub(pages::Page::Worlds) => {
            return format!("↑↓ move  Enter/A select  Tab/Y globe: pick a start  Esc/B {back}");
        }
        Page::Sub(p) if p.is_weather_page() => {
            // One line at 16:9 (the generic hint is longer).
            return format!("↑/↓ move   ←/→ change   Enter/A select   Esc/B {back}");
        }
        // The rider list: information, paged with Left / Right.
        Page::Sub(pages::Page::RiderList) => {
            return format!(
                "Up/Down move   {}Esc/B {back}",
                if list_pages > 1 {
                    "Left/Right page   "
                } else {
                    ""
                }
            );
        }
        _ => {}
    }
    // (Over the workshop the page is narrow and has no tabs beside it: one
    // short line. Enter only rolls the dice for a name, as the page says.)
    if page == Page::Sub(pages::Page::OwnRider) {
        return format!("↑↓ move   ←→ change   Esc/B {back}");
    }
    format!(
        "Up/Down move   {}Enter/A select   Esc/B {}",
        match page {
            Page::Sub(p) if p.is_ride_page() && list_pages > 1 => "Left/Right page   ",
            Page::Sub(p) if p.is_ride_page() => "",
            Page::Sub(_) => "Left/Right change   Q/E, LB/RB tab   ",
            _ => "",
        },
        back
    )
}
