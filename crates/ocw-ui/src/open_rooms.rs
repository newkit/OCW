//! The start room's *Open rooms* in both apps (spec 3.2.8 stage 5): what
//! the pages, the row and the board on the wall show of
//! [`ocw_client::menu::open_rooms`]. The questions to the server are
//! [`crate::rooms`]'.

use bevy::math::Vec3;
use bevy::prelude::*;
use ocw_client::menu::model::{Menu, Page};
use ocw_client::menu::open_rooms::OpenRooms;
use ocw_client::menu::pages::{self as sub, Activate, Row};
use ocw_client::menu::room::RoomRow;
use ocw_render::menu::{CompanionRow, ListRow, MenuCompanion, MenuThing, MenuView};
use ocw_render::room_board::BoardView;
use ocw_render::wall_calendar::CalendarView;
use ocw_render::workshop::WorkshopView;

use crate::menu::MenuState;
use crate::workshop::WorkshopState;
use crate::workshop::camera::{Pose, View};

/// The server's open rooms, as the app knows them.
#[derive(Resource, Debug, Clone, Default)]
pub struct ServerRooms(pub OpenRooms);

/// What hangs on the wall now ([`WorkshopView::board`],
/// [`WorkshopView::calendar`]).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub(crate) struct Wall {
    pub board: BoardView,
    pub calendar: CalendarView,
}

/// Whether `page` is one of the open rooms'.
pub(crate) fn is_page(page: Option<Page>) -> bool {
    matches!(
        page,
        Some(Page::Sub(sub::Page::OpenRooms | sub::Page::OpenRoom(_)))
    )
}

fn known(world: &World) -> OpenRooms {
    world
        .get_resource::<ServerRooms>()
        .map(|r| r.0.clone())
        .unwrap_or_default()
}

/// The second line of the list's row.
pub(crate) fn summary(world: &World) -> String {
    world
        .get_resource::<ServerRooms>()
        .and_then(|r| r.0.summary())
        .unwrap_or_default()
}

/// The rows of the two pages.
pub(crate) fn rows(world: &World, page: sub::Page) -> Vec<Row> {
    world
        .get_resource::<ServerRooms>()
        .map(|r| r.0.rows(page, crate::menu::platform(world)))
        .unwrap_or_default()
}

/// The rows of `menu`'s page as drawn.
fn drawn(open: &OpenRooms, menu: &Menu) -> Vec<ListRow> {
    menu.shown_rows()
        .into_iter()
        .map(|r| {
            let row = r.and_then(|i| menu.all_rows().get(i));
            let look = row.map(|r| open.look(r)).unwrap_or_default();
            ListRow {
                icon: look.icon,
                second: look.second,
                mark: look.mark,
                grey: look.grey,
            }
        })
        .collect()
}

/// The two pages in the menu's view: the narrow panel of the start room's
/// list, and in a wide window beside the list the focused room's card,
/// beside a card the list.
pub(crate) fn dress(world: &World, menu: &Menu, view: &mut MenuView) {
    let open = known(world);
    match menu.page() {
        Some(Page::Sub(sub::Page::OpenRooms)) => {
            view.status = open.status();
            let focused = menu
                .shown_rows()
                .get(menu.focus())
                .copied()
                .flatten()
                .and_then(|i| menu.all_rows().get(i));
            if let Some(Row {
                confirm: Some(Activate::Open(card @ sub::Page::OpenRoom(key))),
                ..
            }) = focused
            {
                let rows = open.rows(*card, crate::menu::platform(world));
                view.companion = Some(MenuCompanion {
                    left: false,
                    title: open.card_title(*key),
                    status: open.card_status(*key),
                    text: open.card(*key),
                    rows: rows
                        .iter()
                        .map(|r| CompanionRow {
                            label: r.label.clone(),
                            row: look(&open, r),
                            current: false,
                        })
                        .collect(),
                    click: Some(menu.focus()),
                });
            }
        }
        Some(Page::Sub(sub::Page::OpenRoom(key))) => {
            view.title = open.card_title(key);
            view.status = open.card_status(key);
            view.text = open.card(key);
            let list = menu.under(&|p| rows(world, p));
            if let Some(list) = list.filter(|l| l.page() == Some(Page::Sub(sub::Page::OpenRooms))) {
                let looks = drawn(&open, &list);
                view.companion = Some(MenuCompanion {
                    left: true,
                    title: sub::Page::OpenRooms.title().into(),
                    status: open.status(),
                    text: Vec::new(),
                    rows: list
                        .labels()
                        .into_iter()
                        .zip(looks)
                        .enumerate()
                        .map(|(i, (label, row))| CompanionRow {
                            label,
                            row,
                            current: i == list.focus(),
                        })
                        .collect(),
                    click: None,
                });
            }
        }
        _ => return,
    }
    view.list = Some(drawn(&open, menu));
}

fn look(open: &OpenRooms, row: &Row) -> ListRow {
    let l = open.look(row);
    ListRow {
        icon: l.icon,
        second: l.second,
        mark: l.mark,
        grey: l.grey,
    }
}

/// The things on the wall that are the same as a row of the room's list
/// (spec 3.2.8), where the still camera shows them: the globe is *Where to
/// ride*, the board is *Open rooms*, the calendar is *Planned rides*.
pub(crate) fn things(world: &World, menu: &Menu) -> Vec<MenuThing> {
    let (Some(s), Some(v)) = (
        world.get_resource::<WorkshopState>(),
        world.get_resource::<WorkshopView>(),
    ) else {
        return Vec::new();
    };
    let Some(scene) = s.scene.as_ref().filter(|w| w.view() == View::Home) else {
        return Vec::new();
    };
    if !v.open || v.moving || v.board.is_none() {
        return Vec::new();
    }
    let pose = Pose {
        eye: v.eye,
        target: v.target,
        fov: v.fov_y,
    };
    let layout = ocw_assets::workshop::layout(v.bikes.len());
    let rows = menu.room_rows();
    [
        (RoomRow::Where, crate::wall_globe::PLACE),
        (RoomRow::Rooms, ocw_render::room_board::PLACE),
        (RoomRow::Planned, ocw_render::wall_calendar::PLACE),
    ]
    .into_iter()
    .filter_map(|(row, place)| {
        Some(MenuThing {
            item: rows.iter().position(|r| *r == Some(row))?,
            rect: place_rect(&pose, scene.aspect, &layout, place)?,
        })
    })
    .collect()
}

/// Where the board is in the window (shares of it: left, top, right,
/// bottom).
pub fn board_rect(
    pose: &Pose,
    aspect: f32,
    layout: &ocw_assets::workshop::Layout,
) -> Option<[f32; 4]> {
    place_rect(pose, aspect, layout, ocw_render::room_board::PLACE)
}

/// Where one of the wall's places is in the window.
pub fn place_rect(
    pose: &Pose,
    aspect: f32,
    layout: &ocw_assets::workshop::Layout,
    place: usize,
) -> Option<[f32; 4]> {
    use ocw_assets::workshop::WALL_OBJECT;
    let at = layout.wall_places()[place];
    let mut r = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for (x, y) in [(-0.5, -0.5), (-0.5, 0.5), (0.5, -0.5), (0.5, 0.5)] {
        let p = at + Vec3::new(x * WALL_OBJECT.x, y * WALL_OBJECT.y, 0.0);
        let n = pose.project(aspect, p)?;
        let (x, y) = ((n.x + 1.0) * 0.5, (1.0 - n.y) * 0.5);
        r = [r[0].min(x), r[1].min(y), r[2].max(x), r[3].max(y)];
    }
    (r[2] > 0.0 && r[0] < 1.0).then_some(r)
}

/// What the board says, and whether its row has the focus.
pub(crate) fn follow_wall(
    rooms: Res<ServerRooms>,
    menu: Option<Res<MenuState>>,
    mut wall: ResMut<Wall>,
) {
    let focused = menu.is_some_and(|m| m.menu.focused_row() == Some(RoomRow::Rooms));
    if rooms.is_changed() {
        let board = rooms.0.board();
        if wall.board.board != board {
            wall.board.board = board;
        }
    }
    if wall.board.focused != focused {
        wall.board.focused = focused;
    }
}
