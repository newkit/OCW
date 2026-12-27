//! The look commands on the cameras, headless: Bevy's own tonemapper
//! tables are there, no renderer (the pixels: `tests/colour_look_gpu.rs`).

use bevy::core_pipeline::tonemapping::TonemappingPlugin;

use super::table::tests::{file, ktx2, warm};
use super::*;
use crate::console::ConsoleCorePlugin;

struct Cams {
    ride: Entity,
    workshop: Entity,
}

/// A ride camera and one as the workshop, portrait and thumbnail cameras
/// are (no [`FollowCamera`]).
fn app() -> (App, Cams) {
    let mut app = headless();
    let ride = app.world_mut().spawn((ride_camera(), FollowCamera)).id();
    let workshop = app.world_mut().spawn(ride_camera()).id();
    app.update();
    (app, Cams { ride, workshop })
}

fn ride_camera() -> impl Bundle {
    (
        Camera3d::default(),
        Hdr,
        Tonemapping::default(),
        ColorGrading::default(),
    )
}

/// No cameras yet.
fn headless() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        ConsoleCorePlugin,
        ColourPlugin,
    ))
    .init_asset::<Image>()
    .init_asset::<bevy::shader::Shader>()
    .add_plugins(TonemappingPlugin);
    app.world_mut().resource_mut::<ConsoleState>().permission = Permission::Dev;
    app
}

/// Runs a console line; its answer.
fn run(app: &mut App, line: &str) -> String {
    let before = app.world().resource::<ConsoleState>().log().len();
    app.world_mut().resource_mut::<ConsoleState>().queue(line);
    app.update();
    let said = app.world().resource::<ConsoleState>().log()[before + 1..].join("\n");
    settle(app);
    said
}

/// Until another strength is mixed.
fn settle(app: &mut App) {
    for _ in 0..2 * FRAMES + 2 {
        app.update();
    }
}

fn tonemapping(app: &App, e: Entity) -> Tonemapping {
    *app.world().get::<Tonemapping>(e).unwrap()
}

fn grading(app: &App, e: Entity) -> ColorGrading {
    app.world().get::<ColorGrading>(e).unwrap().clone()
}

/// The values of a tonemapper table as the renderer would get them.
fn slot(app: &App, of: fn(&TonemappingLuts) -> &Handle<Image>) -> Vec<u8> {
    let id = of(app.world().resource::<TonemappingLuts>()).id();
    let images = app.world().resource::<Assets<Image>>();
    images.get(id).unwrap().data.clone().unwrap()
}

/// A file of this test in the temp folder, removed at the end.
struct File(std::path::PathBuf);

impl File {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let p = std::env::temp_dir().join(format!("ocw-look-{}-{name}", std::process::id()));
        std::fs::write(&p, bytes).unwrap();
        Self(p)
    }

    fn path(&self) -> String {
        self.0.display().to_string()
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A new profile: the whole look on the ride camera from its first frame,
/// and nothing of it in the workshop.
#[test]
fn a_ride_begins_with_the_whole_look() {
    let (mut app, cams) = app();
    assert_eq!(app.world().resource::<ColourLook>().strength(), 1.0);
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
    assert_eq!(tonemapping(&app, cams.workshop), Tonemapping::TonyMcMapface);
    assert_eq!(grading(&app, cams.ride), ColorGrading::default());
    assert_eq!(run(&mut app, "look.vivid"), "Vivid color mode 100 %");
    let before = slot(&app, |l| &l.blender_filmic);
    let tony = Table::of_tony(&super::table::tests::tony()).unwrap();
    assert!(before != tony.image().data.unwrap());
    // At rest nothing is written again.
    let tick = app.world().read_change_tick();
    settle(&mut app);
    let t = app.world().entity(cams.ride).get_ref::<Tonemapping>();
    assert!(
        !t.unwrap()
            .last_changed()
            .is_newer_than(tick, app.world().read_change_tick())
    );
    assert!(before == slot(&app, |l| &l.blender_filmic));
}

/// "Vivid color mode" at 0 %: the camera as it was before there was a look
/// – Bevy's own tonemapper with its own table, untouched, and no grading.
#[test]
fn vivid_at_zero_is_the_camera_before() {
    let (mut app, cams) = app();
    let own = super::table::tests::tony();
    for line in ["look.vivid 0", "look.vivid 40", "look.vivid 0"] {
        run(&mut app, line);
    }
    let plain = (
        Camera3d::default(),
        Tonemapping::default(),
        ColorGrading::default(),
    );
    assert_eq!(tonemapping(&app, cams.ride), plain.1);
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::TonyMcMapface);
    assert_eq!(grading(&app, cams.ride), plain.2);
    assert!(slot(&app, |l| &l.tony_mc_mapface) == own.data.unwrap());
}

/// The slider: while the next strength is mixed the last one stays, whole;
/// from 0 the plain picture stays until the new one is there (never what an
/// earlier strength left).
#[test]
fn another_strength_comes_whole() {
    let (mut app, cams) = app();
    let filmic = |app: &App| slot(app, |l| &l.blender_filmic);
    let full = filmic(&app);
    let set = |app: &mut App, s: f32| app.world_mut().resource_mut::<ColourLook>().set_vivid(s);
    set(&mut app, 0.5);
    for _ in 0..FRAMES - 1 {
        app.update();
        assert!(filmic(&app) == full);
        assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
    }
    app.update();
    let half = filmic(&app);
    assert!(half != full);
    set(&mut app, 0.0);
    app.update();
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::TonyMcMapface);
    set(&mut app, 0.25);
    for _ in 0..FRAMES - 1 {
        app.update();
        assert_eq!(tonemapping(&app, cams.ride), Tonemapping::TonyMcMapface);
    }
    app.update();
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
    assert!(filmic(&app) != half);
}

/// A ride that starts at 0 %: the table is made with the first camera (tens
/// of milliseconds, under the start cover), not at the slider's first move,
/// which mixes it in parts like every other one.
#[test]
fn a_start_at_zero_has_the_table_ready() {
    let mut app = headless();
    app.world_mut().resource_mut::<ColourLook>().set_vivid(0.0);
    let own = slot(&app, |l| &l.blender_filmic);
    let ride = app.world_mut().spawn((ride_camera(), FollowCamera)).id();
    app.update();
    let made = |app: &App| {
        let b = &app.world().resource::<Slot>().blend;
        Arc::as_ptr(&b.as_ref().expect("made at 0 % too").1)
    };
    let first = made(&app);
    settle(&mut app);
    assert_eq!(tonemapping(&app, ride), Tonemapping::TonyMcMapface);
    assert!(slot(&app, |l| &l.blender_filmic) == own, "nothing is mixed");
    app.world_mut().resource_mut::<ColourLook>().set_vivid(0.5);
    for _ in 0..FRAMES - 1 {
        app.update();
        assert_eq!(tonemapping(&app, ride), Tonemapping::TonyMcMapface);
    }
    app.update();
    assert_eq!(tonemapping(&app, ride), Tonemapping::BlenderFilmic);
    assert_eq!(made(&app), first, "made once");
}

/// The look is in the list of plugins both apps add: without it a ride has
/// the colours before and the slider's command is unknown.
#[test]
fn the_apps_plugins_bring_the_look() {
    use bevy::render::RenderPlugin;
    use bevy::render::settings::{RenderCreation, WgpuSettings};
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(RenderPlugin {
                // No GPU.
                render_creation: RenderCreation::Automatic(Box::new(WgpuSettings {
                    backends: None,
                    ..default()
                })),
                ..default()
            })
            .set(WindowPlugin {
                primary_window: None,
                ..default()
            })
            .disable::<bevy::log::LogPlugin>()
            .disable::<bevy::winit::WinitPlugin>(),
    )
    .add_plugins(crate::OcwRenderPlugins);
    assert!(app.is_plugin_added::<ColourPlugin>());
    assert_eq!(app.world().resource::<ColourLook>().strength(), 1.0);
}

/// Without HDR (WebGL 2) every mesh pipeline has the tonemapper in it: it
/// changes once, when the slider rests, and 0 looks like 0 until then.
#[test]
fn without_hdr_the_tonemapper_waits_for_the_slider() {
    let (mut app, cams) = app();
    app.world_mut().entity_mut(cams.ride).remove::<Hdr>();
    app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
        std::time::Duration::from_millis(20),
    ));
    app.world_mut().resource_mut::<ColourLook>().set_vivid(0.0);
    for _ in 0..20 {
        app.update();
        assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
    }
    let own = super::table::tests::tony();
    let today = Blend::new(&Table::of_tony(&own).unwrap(), &vivid::table(&own).unwrap());
    let zero = today.at(Weights::default()).image().data.unwrap();
    assert!(slot(&app, |l| &l.blender_filmic) == zero);
    for _ in 0..10 {
        app.update();
    }
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::TonyMcMapface);
}

/// Under the start cover the ride camera has each of the two tonemappers
/// once, so the first move of the slider from or to 0 compiles nothing.
#[test]
fn both_pipelines_are_compiled_under_the_cover() {
    for strength in [1.0, 0.0] {
        let (mut app, cams) = app();
        app.world_mut()
            .resource_mut::<ColourLook>()
            .set_vivid(strength);
        settle(&mut app);
        let rest = tonemapping(&app, cams.ride);
        app.insert_resource(PipelineWarmup {
            wanted: true,
            scene_ready: true,
            ..default()
        });
        let seen: Vec<_> = (0..4)
            .map(|_| {
                app.update();
                tonemapping(&app, cams.ride)
            })
            .collect();
        assert!(seen[0] != rest, "{seen:?}");
        assert_eq!(&seen[1..], [rest; 3]);
    }
}

/// At night the brightness is today's and half of the colour stays; by day
/// the whole grade; between them many small steps.
#[test]
fn the_night_keeps_its_brightness() {
    assert_eq!(weights(1.0, 0.0), Weights::even(1.0));
    let night = weights(1.0, 1.0);
    assert_eq!((night.light, night.colour), (0.0, NIGHT_COLOUR));
    assert_eq!(weights(0.0, 0.4), Weights::default());
    let mut last = weights(1.0, 0.0);
    for i in 1..=100 {
        let w = weights(1.0, i as f32 / 100.0);
        assert!(w.light <= last.light && last.light - w.light < 0.07);
        last = w;
    }

    // In the app: the view's own daylight.
    let (mut app, cams) = app();
    let day = slot(&app, |l| &l.blender_filmic);
    let zone = ocw_sky::Zone::utc();
    let mut view = RideView::new(ocw_world::Route::test_loop());
    // Vaduz, 2026-06-21 23:00 UTC.
    let sky = ocw_sky::Sky::at(1_782_082_800_000, &zone, (47.14, 9.52), 0.1);
    assert_eq!(sky.light.darkness, 1.0);
    view.sky = Some(crate::sky::SkyView {
        sky,
        hud: String::new(),
    });
    app.insert_resource(view);
    settle(&mut app);
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
    let dark = slot(&app, |l| &l.blender_filmic);
    assert!(dark != day);
    // A grey in the dark is as bright as without the look.
    let own = super::table::tests::tony();
    let today = Table::of_tony(&own).unwrap();
    let at = |d: &[u8], i: usize| {
        let p = 8 * (i + table::SIZE * (i + table::SIZE * i));
        half::f16::from_le_bytes([d[p + 2], d[p + 3]]).to_f32()
    };
    for i in [24, 28, 32] {
        let (now, was) = (at(&dark, i), today.at(i, i, i)[1]);
        assert!((now / was - 1.0).abs() < 0.03, "{i}: {was} → {now}");
        assert!(at(&day, i) != was);
    }
}

#[test]
fn a_tonemapper_goes_on_the_ride_camera_alone() {
    let (mut app, cams) = app();
    for (name, t) in TONEMAPPERS {
        assert!(run(&mut app, &format!("look.tonemapper {name}")).contains(name));
        assert_eq!(tonemapping(&app, cams.ride), t);
        assert_eq!(tonemapping(&app, cams.workshop), Tonemapping::TonyMcMapface);
    }
    run(&mut app, "look.tonemapper sepia");
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::KhronosPbrNeutral);
}

/// The table is what the ride camera's tonemapper reads, and not what the
/// workshop's does; a new camera of the ride gets it too.
#[test]
fn a_table_is_bound_for_the_ride_camera_and_not_for_the_workshop() {
    let (mut app, cams) = app();
    let tony = slot(&app, |l| &l.tony_mc_mapface);
    let look = File::new("warm.ktx2", &file(&warm()));
    let said = run(&mut app, &format!("look.table {}", look.path()));
    assert!(
        said.contains("at 100 %") && !said.contains("not HDR"),
        "{said}"
    );
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
    assert_eq!(tonemapping(&app, cams.workshop), Tonemapping::TonyMcMapface);
    // The file's own values, to the bit.
    assert!(slot(&app, |l| &l.blender_filmic) == warm().image().data.unwrap());
    assert!(slot(&app, |l| &l.tony_mc_mapface) == tony);

    let second = app
        .world_mut()
        .spawn((
            Camera3d::default(),
            Tonemapping::default(),
            ColorGrading::default(),
            FollowCamera,
        ))
        .id();
    app.update();
    assert_eq!(tonemapping(&app, second), Tonemapping::BlenderFilmic);
    // That one is not HDR (WebGL 2): the command says what it leaves out.
    assert!(run(&mut app, "look.table").contains("the clouds, rain and spray stay"));

    assert_eq!(run(&mut app, "look.tonemapper agx").lines().count(), 1);
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::AgX);
    assert!(run(&mut app, "look.strength 50").contains("no table"));
}

/// Strength 0 is not a table that looks like today's: it is today's
/// camera, so today's picture to the bit.
#[test]
fn strength_zero_is_todays_camera() {
    let (mut app, cams) = app();
    let look = File::new("zero.ktx2", &file(&warm()));
    run(&mut app, "look.vivid 0");
    let filmic = slot(&app, |l| &l.blender_filmic);
    let said = run(&mut app, &format!("look.table {} 0", look.path()));
    assert!(said.contains("at 0 %"), "{said}");
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::TonyMcMapface);
    assert!(slot(&app, |l| &l.blender_filmic) == filmic);

    // Half way: a table between the two, and back.
    run(&mut app, "look.strength 50");
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
    let half = slot(&app, |l| &l.blender_filmic);
    let tony = Table::of_tony(&super::table::tests::tony()).unwrap();
    // As the file has it: in 16-bit floats.
    let graded = Table::from_ktx2(&file(&warm())).unwrap();
    assert!(
        half == Blend::new(&tony, &graded)
            .at(Weights::even(0.5))
            .image()
            .data
            .unwrap()
    );
    run(&mut app, "look.strength 100");
    assert!(slot(&app, |l| &l.blender_filmic) == warm().image().data.unwrap());
    run(&mut app, "look.strength 0");
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::TonyMcMapface);
    assert_eq!(grading(&app, cams.ride), ColorGrading::default());
    for wrong in ["-1", "101", "half", "nan"] {
        run(&mut app, &format!("look.strength -- {wrong}"));
        assert_eq!(
            app.world().resource::<ColourLook>().strength(),
            0.0,
            "{wrong}"
        );
    }
    run(&mut app, "look.table off");
    assert_eq!(run(&mut app, "look.table"), "tonemapper tony, no table");
}

/// A wrong file gives its reason and leaves the look that was there.
#[test]
fn a_wrong_file_leaves_the_picture_alone() {
    let (mut app, cams) = app();
    let good = File::new("good.ktx2", &file(&warm()));
    run(&mut app, &format!("look.table {} 70", good.path()));
    let was = slot(&app, |l| &l.blender_filmic);
    let small = File::new("small.ktx2", &ktx2([16, 16, 16], &[0; 16 * 16 * 16 * 8]));
    let text = File::new("text.ktx2", b"a look, but as text");
    for (path, why) in [
        (small.path(), "16 × 16 × 16"),
        (text.path(), "not a KTX2 file"),
        ("/nowhere/look.ktx2".into(), "/nowhere/look.ktx2"),
    ] {
        let said = run(&mut app, &format!("look.table {path}"));
        assert!(said.contains(why), "{said}");
        assert!(said.contains("The picture stays as it was"), "{said}");
        assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
        assert!(slot(&app, |l| &l.blender_filmic) == was);
        assert!((app.world().resource::<ColourLook>().strength() - 0.7).abs() < 1e-6);
    }
}

/// The browser fetches: the answer of the last file asked for counts.
#[test]
fn a_fetched_table_arrives_later() {
    let (mut app, cams) = app();
    app.insert_resource(FetchTable(|_, _| {}));
    assert_eq!(
        run(&mut app, "look.table looks/a.ktx2"),
        "loading looks/a.ktx2"
    );
    run(&mut app, "look.table looks/b.ktx2 40");
    let inbox = app.world().resource::<TableInbox>().clone();
    inbox.put("looks/a.ktx2".into(), Ok(file(&warm())));
    app.update();
    assert_eq!(app.world().resource::<ColourLook>().strength(), 1.0);
    inbox.put("looks/b.ktx2".into(), Ok(file(&warm())));
    app.update();
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
    assert!((app.world().resource::<ColourLook>().strength() - 0.4).abs() < 1e-6);
    run(&mut app, "look.table looks/c.ktx2");
    inbox.put("looks/c.ktx2".into(), Err("HTTP 404".into()));
    app.update();
    let log = app.world().resource::<ConsoleState>().log().join("\n");
    assert!(log.contains("looks/c.ktx2: HTTP 404"), "{log}");
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
}

#[test]
fn a_grade_goes_on_the_ride_camera_alone() {
    let (mut app, cams) = app();
    let said = run(
        &mut app,
        "look.grade exposure=-0.5 shadows.lift=0.02 post_saturation=1.2 midtones_end=0.9",
    );
    assert!(
        said.contains("exposure=-0.5") && said.contains("shadows.lift=0.02"),
        "{said}"
    );
    let g = grading(&app, cams.ride);
    assert_eq!((g.global.exposure, g.shadows.lift), (-0.5, 0.02));
    assert_eq!(g.global.midtones_range, 0.2..0.9);
    assert_eq!(grading(&app, cams.workshop), ColorGrading::default());
    // One wrong word: none of them.
    for wrong in [
        "look.grade exposure=1 glow=2",
        "look.grade exposure=1 shadows.shine=2",
        "look.grade exposure=much",
        "look.grade exposure",
        "look.grade exposure=1 midtones_start=1.5",
    ] {
        assert!(run(&mut app, wrong).contains("error"), "{wrong}");
        assert_eq!(grading(&app, cams.ride), g, "{wrong}");
    }
    run(&mut app, "look.grade off");
    assert_eq!(grading(&app, cams.ride), ColorGrading::default());
}

/// Developer commands: not on a remote server that does not allow them.
#[test]
fn the_commands_are_for_developers() {
    let (mut app, cams) = app();
    app.world_mut().resource_mut::<ConsoleState>().permission = Permission::User;
    for line in [
        "look.tonemapper agx",
        "look.table x",
        "look.strength 5",
        "look.grade hue=1",
    ] {
        run(&mut app, line);
    }
    assert_eq!(tonemapping(&app, cams.ride), Tonemapping::BlenderFilmic);
    assert_eq!(app.world().resource::<ColourLook>().strength(), 1.0);
    assert_eq!(grading(&app, cams.ride), ColorGrading::default());
    // The setting's own command is for everyone.
    run(&mut app, "look.vivid 30");
    assert_eq!(app.world().resource::<ColourLook>().strength(), 0.3);
}
