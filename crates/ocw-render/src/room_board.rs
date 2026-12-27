//! The start room's board of open rooms in the renderer (spec 3.2.8 stage
//! 5): the chalkboard of [`ocw_assets::workshop::room_board`] on the wall
//! opposite the bikes while [`WorkshopView::board`] says so. What stands on
//! it is drawn when it changes – on a thread on the desktop, between two
//! frames in the browser – and the picture before stays until then; the rim
//! round the frame shows the focus. Nothing of it glows: the wall's own
//! light falls on it ([`WorkshopView::wall_lights`]).

use std::sync::{Arc, Mutex};

use bevy::light::NotShadowCaster;
use bevy::prelude::*;

pub use ocw_assets::workshop::room_board::{
    BOARD_NAME_CHARS, BOARD_ROOMS, Board, BoardRiders, BoardRow, PLACE, face_size, model, render,
    row_text_m,
};

use crate::font::{BrandFont, UI_FONT};
use crate::workshop::{LAYER, WorkshopView};
use crate::workshop_decor::{atlas_image_wh, decor_mesh};

/// The board as the app wants it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BoardView {
    pub board: Board,
    /// Its row of the list has the focus.
    pub focused: bool,
}

/// The board's root (tests).
#[derive(Component)]
pub struct RoomBoard;
/// The rim that shows the focus.
#[derive(Component)]
pub struct BoardRim;

type Slot = Arc<Mutex<Option<Vec<u8>>>>;

#[derive(Resource, Default)]
struct Drawn {
    /// The root, and the bikes the room was laid out for.
    root: Option<(Entity, usize)>,
    face: Handle<StandardMaterial>,
    /// What the picture shows or is being drawn, and with which font.
    want: Option<(Board, bool)>,
    job: Option<Slot>,
    /// Pictures finished so far.
    pictures: u32,
}

/// How many pictures of the board were drawn (tests, the log).
pub fn pictures(world: &World) -> u32 {
    world.get_resource::<Drawn>().map_or(0, |d| d.pictures)
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<Drawn>()
        .add_systems(Update, (hang, write).chain());
}

/// Hangs the board up and takes it down.
fn hang(
    mut commands: Commands,
    view: Res<WorkshopView>,
    mut drawn: ResMut<Drawn>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut rim: Query<&mut Visibility, With<BoardRim>>,
) {
    let want = view.board.as_ref().filter(|_| view.open);
    let bikes = view.bikes.len();
    if want.is_none() || drawn.root.is_some_and(|(_, n)| n != bikes) {
        if let Some((e, _)) = drawn.root.take() {
            commands.entity(e).despawn();
            *drawn = Drawn {
                pictures: drawn.pictures,
                ..default()
            };
        }
        if want.is_none() {
            return;
        }
    }
    let seen = |on: bool| {
        if on {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        }
    };
    let focused = want.is_some_and(|b| b.focused);
    if drawn.root.is_some() {
        for mut v in &mut rim {
            v.set_if_neq(seen(focused));
        }
        return;
    }
    let layer = || bevy::camera::visibility::RenderLayers::layer(LAYER);
    let m = model(&ocw_assets::workshop::layout(bikes));
    // Slate until the first picture is there.
    let face = materials.add(StandardMaterial {
        base_color: Color::srgb_u8(0x2C, 0x4A, 0x3E),
        perceptual_roughness: 0.95,
        ..default()
    });
    let wood = materials.add(StandardMaterial {
        perceptual_roughness: 0.7,
        ..default()
    });
    let gold = materials.add(StandardMaterial {
        base_color: crate::menu::FOCUS,
        emissive: LinearRgba::from(crate::menu::FOCUS) * 2.0,
        ..default()
    });
    let root = commands
        .spawn((
            Transform::default(),
            Visibility::default(),
            RoomBoard,
            layer(),
        ))
        .id();
    for (p, mat, is_rim) in [
        (&m.face, face.clone(), false),
        (&m.frame, wood, false),
        (&m.rim, gold, true),
    ] {
        let mut e = commands.spawn((
            Mesh3d(meshes.add(decor_mesh(p))),
            MeshMaterial3d(mat),
            Transform::default(),
            NotShadowCaster,
            ChildOf(root),
            layer(),
        ));
        if is_rim {
            e.insert((BoardRim, seen(focused)));
        }
    }
    drawn.root = Some((root, bikes));
    drawn.face = face;
}

/// Writes on it what changed.
fn write(
    view: Res<WorkshopView>,
    mut drawn: ResMut<Drawn>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    brand: Option<Res<BrandFont>>,
) {
    if drawn.root.is_none() {
        return;
    }
    let done = drawn
        .job
        .as_ref()
        .and_then(|j| j.lock().ok().and_then(|mut s| s.take()));
    if let Some(rgba) = done {
        drawn.job = None;
        drawn.pictures += 1;
        let (w, h) = ocw_assets::workshop::room_board::PIXELS;
        let img = images.add(atlas_image_wh(w, h, rgba));
        if let Some(mut m) = materials.get_mut(&drawn.face) {
            m.base_color = Color::WHITE;
            m.base_color_texture = Some(img);
        }
    }
    let Some(b) = view.board.as_ref() else { return };
    let present = brand.as_ref().is_some_and(|b| b.present());
    let same = drawn
        .want
        .as_ref()
        .is_some_and(|(have, font)| *have == b.board && *font == present);
    if same || drawn.job.is_some() {
        return;
    }
    let slot = Slot::default();
    drawn.want = Some((b.board.clone(), present));
    drawn.job = Some(slot.clone());
    let heading = brand
        .as_ref()
        .map_or(crate::font::HEADING_FALLBACK, |b| b.heading_bytes());
    let fallback = crate::font::HEADING_FALLBACK;
    #[cfg(target_arch = "wasm32")]
    {
        let p = render(&b.board, &[heading, fallback, UI_FONT]);
        *slot.lock().expect("just made") = Some(p.data().to_vec());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (heading, board) = (heading.to_vec(), b.board.clone());
        let to = slot.clone();
        let spawned = std::thread::Builder::new()
            .name("room-board".into())
            .spawn(move || {
                let p = render(&board, &[&heading, fallback, UI_FONT]);
                if let Ok(mut s) = to.lock() {
                    *s = Some(p.data().to_vec());
                }
            });
        if let Err(e) = spawned {
            warn!("the board of open rooms is not drawn: {e}");
            drawn.job = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut app = App::new();
        app.insert_resource(WorkshopView {
            open: true,
            ..default()
        })
        .insert_resource(Assets::<Mesh>::default())
        .insert_resource(Assets::<Image>::default())
        .insert_resource(Assets::<StandardMaterial>::default());
        build(&mut app);
        app
    }

    fn set(app: &mut App, title: &str, focused: bool) {
        app.world_mut().resource_mut::<WorkshopView>().board = Some(BoardView {
            board: Board {
                title: title.into(),
                ..default()
            },
            focused,
        });
    }

    fn drawn(app: &mut App, n: u32) {
        for _ in 0..2000 {
            app.update();
            if pictures(app.world()) >= n {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("no picture {n}");
    }

    /// It hangs only while the view has it, is drawn anew only when what it
    /// says changes, and its rim shows the focus.
    #[test]
    fn it_is_drawn_when_it_changes() {
        let mut app = app();
        let there = |app: &mut App| {
            app.world_mut()
                .query_filtered::<(), With<RoomBoard>>()
                .iter(app.world())
                .count()
        };
        app.update();
        assert_eq!(there(&mut app), 0);
        set(&mut app, "Open rooms", false);
        drawn(&mut app, 1);
        assert_eq!(there(&mut app), 1);
        set(&mut app, "Open rooms", true);
        for _ in 0..20 {
            app.update();
        }
        assert_eq!(pictures(app.world()), 1, "the focus is no new picture");
        let rim = app
            .world_mut()
            .query_filtered::<&Visibility, With<BoardRim>>()
            .single(app.world())
            .copied();
        assert_eq!(rim.unwrap(), Visibility::Inherited);
        set(&mut app, "Changed", true);
        drawn(&mut app, 2);
        app.world_mut().resource_mut::<WorkshopView>().board = None;
        app.update();
        assert_eq!(there(&mut app), 0);
    }
}
