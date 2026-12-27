//! A thing on the start room's wall whose face is a picture (spec 3.2.8):
//! the board of open rooms ([`crate::room_board`]) and the calendar
//! ([`crate::wall_calendar`]). It hangs while [`WorkshopView`] has it. What
//! stands on it is drawn when it changes – on a thread on the desktop,
//! between two frames in the browser – and the picture before stays until
//! then; the rim round it shows the focus. Nothing of it glows: the wall's
//! own light falls on it ([`WorkshopView::wall_lights`]).

use std::marker::PhantomData;
use std::sync::{Arc, Mutex};

use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use ocw_assets::posters::tiny_skia::Pixmap;
use ocw_assets::workshop::{Layout, room_board::BoardModel};

use crate::font::{BrandFont, UI_FONT};
use crate::workshop::{LAYER, WorkshopView};
use crate::workshop_decor::{atlas_image_wh, decor_mesh};

/// What stands on such a thing.
pub trait WallPicture: Clone + PartialEq + Send + Sync + 'static {
    /// Its root and the rim that shows the focus (queries, tests).
    type Root: Component + Default;
    type Rim: Component + Default;
    /// Its thread and the log.
    const NAME: &'static str;
    const PIXELS: (u32, u32);
    /// The face until the first picture is there.
    const BLANK: Color;
    /// What the view has, and whether its row has the focus.
    fn of(view: &WorkshopView) -> Option<(&Self, bool)>;
    fn model(l: &Layout) -> BoardModel;
    fn render(&self, fonts: &[&[u8]]) -> Pixmap;
}

type Slot = Arc<Mutex<Option<Vec<u8>>>>;

#[derive(Resource)]
struct Drawn<T: WallPicture> {
    /// The root, and the bikes the room was laid out for.
    root: Option<(Entity, usize)>,
    face: Handle<StandardMaterial>,
    /// What the picture shows or is being drawn, and with which font.
    want: Option<(T, bool)>,
    job: Option<Slot>,
    /// Pictures finished so far.
    pictures: u32,
    of: PhantomData<T>,
}

impl<T: WallPicture> Default for Drawn<T> {
    fn default() -> Self {
        Self {
            root: None,
            face: Handle::default(),
            want: None,
            job: None,
            pictures: 0,
            of: PhantomData,
        }
    }
}

/// How many pictures of it were drawn (tests, the log).
pub fn pictures<T: WallPicture>(world: &World) -> u32 {
    world.get_resource::<Drawn<T>>().map_or(0, |d| d.pictures)
}

pub(crate) fn build<T: WallPicture>(app: &mut App) {
    app.init_resource::<Drawn<T>>()
        .add_systems(Update, (hang::<T>, write::<T>).chain());
}

/// Hangs it up and takes it down.
fn hang<T: WallPicture>(
    mut commands: Commands,
    view: Res<WorkshopView>,
    mut drawn: ResMut<Drawn<T>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut rim: Query<&mut Visibility, With<T::Rim>>,
) {
    let want = T::of(&view).filter(|_| view.open);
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
    let focused = want.is_some_and(|(_, f)| f);
    if drawn.root.is_some() {
        for mut v in &mut rim {
            v.set_if_neq(seen(focused));
        }
        return;
    }
    let layer = || bevy::camera::visibility::RenderLayers::layer(LAYER);
    let m = T::model(&ocw_assets::workshop::layout(bikes));
    let face = materials.add(StandardMaterial {
        base_color: T::BLANK,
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
            T::Root::default(),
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
            e.insert((T::Rim::default(), seen(focused)));
        }
    }
    drawn.root = Some((root, bikes));
    drawn.face = face;
}

/// Writes on it what changed.
fn write<T: WallPicture>(
    view: Res<WorkshopView>,
    mut drawn: ResMut<Drawn<T>>,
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
        let (w, h) = T::PIXELS;
        let img = images.add(atlas_image_wh(w, h, rgba));
        if let Some(mut m) = materials.get_mut(&drawn.face) {
            m.base_color = Color::WHITE;
            m.base_color_texture = Some(img);
        }
    }
    let Some((b, _)) = T::of(&view) else { return };
    let present = brand.as_ref().is_some_and(|b| b.present());
    let same = drawn
        .want
        .as_ref()
        .is_some_and(|(have, font)| have == b && *font == present);
    if same || drawn.job.is_some() {
        return;
    }
    let slot = Slot::default();
    drawn.want = Some((b.clone(), present));
    drawn.job = Some(slot.clone());
    let heading = brand
        .as_ref()
        .map_or(crate::font::HEADING_FALLBACK, |b| b.heading_bytes());
    let fallback = crate::font::HEADING_FALLBACK;
    #[cfg(target_arch = "wasm32")]
    {
        let p = b.render(&[heading, fallback, UI_FONT]);
        *slot.lock().expect("just made") = Some(p.data().to_vec());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (heading, board) = (heading.to_vec(), b.clone());
        let to = slot.clone();
        let spawned = std::thread::Builder::new()
            .name(T::NAME.into())
            .spawn(move || {
                let p = board.render(&[&heading, fallback, UI_FONT]);
                if let Ok(mut s) = to.lock() {
                    *s = Some(p.data().to_vec());
                }
            });
        if let Err(e) = spawned {
            warn!("the {} is not drawn: {e}", T::NAME);
            drawn.job = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room_board::{Board, BoardView, RoomBoard};
    use crate::wall_calendar::{Calendar, CalendarView, Sheet};

    fn app() -> App {
        let mut app = App::new();
        app.insert_resource(WorkshopView {
            open: true,
            ..default()
        })
        .insert_resource(Assets::<Mesh>::default())
        .insert_resource(Assets::<Image>::default())
        .insert_resource(Assets::<StandardMaterial>::default());
        build::<Board>(&mut app);
        build::<Sheet>(&mut app);
        app
    }

    fn hung<T: WallPicture>(app: &mut App) -> usize {
        app.world_mut()
            .query_filtered::<(), With<T::Root>>()
            .iter(app.world())
            .count()
    }

    /// Each hangs only while the view has it, is drawn anew only when what
    /// it says changes, and its rim shows the focus.
    fn drawn_when_it_changes<T: WallPicture>(set: fn(&mut WorkshopView, Option<(&str, bool)>)) {
        let mut app = app();
        let put = |app: &mut App, to| set(&mut app.world_mut().resource_mut(), to);
        let drawn = |app: &mut App, n: u32| {
            for _ in 0..2000 {
                app.update();
                if pictures::<T>(app.world()) >= n {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            panic!("no picture {n}");
        };
        app.update();
        assert_eq!(hung::<T>(&mut app), 0);
        put(&mut app, Some(("One", false)));
        drawn(&mut app, 1);
        assert_eq!(hung::<T>(&mut app), 1);
        put(&mut app, Some(("One", true)));
        for _ in 0..20 {
            app.update();
        }
        assert_eq!(pictures::<T>(app.world()), 1, "the focus is no new picture");
        let rim = app
            .world_mut()
            .query_filtered::<&Visibility, With<T::Rim>>()
            .single(app.world())
            .copied();
        assert_eq!(rim.unwrap(), Visibility::Inherited);
        put(&mut app, Some(("Changed", true)));
        drawn(&mut app, 2);
        put(&mut app, None);
        app.update();
        assert_eq!(hung::<T>(&mut app), 0);
    }

    #[test]
    fn the_board_is_drawn_when_it_changes() {
        drawn_when_it_changes::<Board>(|v, to| {
            v.board = to.map(|(title, focused)| BoardView {
                board: Board {
                    title: title.into(),
                    ..default()
                },
                focused,
            });
        });
    }

    #[test]
    fn the_calendar_is_drawn_when_it_changes() {
        drawn_when_it_changes::<Sheet>(|v, to| {
            v.calendar = to.map(|(title, focused)| CalendarView {
                sheet: Sheet {
                    title: title.into(),
                    ..default()
                },
                focused,
            });
        });
        // Beside each other, each its own.
        let mut app = app();
        {
            let mut v = app.world_mut().resource_mut::<WorkshopView>();
            v.board = Some(default());
            v.calendar = Some(default());
        }
        app.update();
        let n = |app: &mut App| (hung::<Board>(app), hung::<Sheet>(app));
        assert_eq!(n(&mut app), (1, 1));
        let w = app.world_mut();
        assert_eq!(w.query::<(&RoomBoard, &Calendar)>().iter(w).count(), 0);
    }
}
