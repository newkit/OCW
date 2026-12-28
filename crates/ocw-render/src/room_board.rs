//! The start room's board of open rooms in the renderer (spec 3.2.8 stage
//! 5): the chalkboard of [`ocw_assets::workshop::room_board`] on the wall
//! opposite the bikes while [`WorkshopView::board`] says so
//! ([`crate::wall_picture`]).

use bevy::prelude::*;
use ocw_assets::posters::tiny_skia::Pixmap;
use ocw_assets::workshop::Layout;

pub use ocw_assets::workshop::room_board::{
    BOARD_NAME_CHARS, BOARD_ROOMS, Board, BoardModel, BoardRiders, BoardRow, PIXELS, PLACE,
    face_size, model, render, row_text_m,
};

use crate::wall_picture::WallPicture;
use crate::workshop::WorkshopView;

/// The board as the app wants it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BoardView {
    pub board: Board,
    /// Its row of the list has the focus.
    pub focused: bool,
}

/// The board's root (tests).
#[derive(Component, Default)]
pub struct RoomBoard;
/// The rim that shows the focus.
#[derive(Component, Default)]
pub struct BoardRim;

impl WallPicture for Board {
    type Root = RoomBoard;
    type Rim = BoardRim;
    const NAME: &'static str = "room-board";
    const PIXELS: (u32, u32) = PIXELS;
    /// Slate.
    const BLANK: Color = Color::srgb(0.173, 0.29, 0.243);

    fn of(view: &WorkshopView) -> Option<(&Self, bool)> {
        view.board.as_ref().map(|b| (&b.board, b.focused))
    }
    fn model(l: &Layout) -> BoardModel {
        model(l)
    }
    fn render(&self, fonts: &[&[u8]]) -> Pixmap {
        render(self, fonts)
    }
}

/// How many pictures of the board were drawn (tests, the log).
pub fn pictures(world: &World) -> u32 {
    crate::wall_picture::pictures::<Board>(world)
}
