//! The start room's wall calendar in the renderer (spec 3.2.8 stage 7): the
//! paper month of [`ocw_assets::workshop::wall_calendar`] while
//! [`WorkshopView::calendar`] says so ([`crate::wall_picture`]).

use bevy::prelude::*;
use ocw_assets::posters::tiny_skia::Pixmap;
use ocw_assets::workshop::Layout;
use ocw_assets::workshop::room_board::BoardModel;

pub use ocw_assets::workshop::wall_calendar::{
    Day, NEXT_RIDES, NextRide, PIXELS, PLACE, Sheet, arrow_rects, day_rect, model, next_text_m,
    on_face, render,
};

use crate::wall_picture::WallPicture;
use crate::workshop::WorkshopView;

/// The calendar as the app wants it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CalendarView {
    pub sheet: Sheet,
    /// Its row of the list has the focus.
    pub focused: bool,
}

/// The calendar's root (tests).
#[derive(Component, Default)]
pub struct Calendar;
/// The rim that shows the focus.
#[derive(Component, Default)]
pub struct CalendarRim;

impl WallPicture for Sheet {
    type Root = Calendar;
    type Rim = CalendarRim;
    const NAME: &'static str = "wall-calendar";
    const PIXELS: (u32, u32) = PIXELS;
    /// Paper.
    const BLANK: Color = Color::srgb(0.96, 0.945, 0.9);

    fn of(view: &WorkshopView) -> Option<(&Self, bool)> {
        view.calendar.as_ref().map(|c| (&c.sheet, c.focused))
    }
    fn model(l: &Layout) -> BoardModel {
        model(l)
    }
    fn render(&self, fonts: &[&[u8]]) -> Pixmap {
        render(self, fonts)
    }
}

/// How many pictures of the calendar were drawn (tests, the log).
pub fn pictures(world: &World) -> u32 {
    crate::wall_picture::pictures::<Sheet>(world)
}
